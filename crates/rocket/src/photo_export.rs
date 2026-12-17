//! Export original photos and videos, independent of display and playback transforms.
use crate::images;
use image::{DynamicImage, RgbaImage};
use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(Clone)]
pub struct PhotoTarget {
    pub uid: String,
    pub url: String,
    pub video_url: Option<String>,
}
impl PhotoTarget {
    pub fn new(uid: &str, url: &str, video_url: Option<&str>) -> Self {
        Self {
            uid: uid.into(),
            url: url.into(),
            video_url: video_url.filter(|s| !s.is_empty()).map(str::to_owned),
        }
    }
}
#[derive(Clone, Copy)]
pub enum Action {
    Download,
    DownloadVideo,
    Copy,
}

// Each login gets a new gate even if the UID is unchanged.
#[derive(Clone)]
pub struct Session(Arc<Mutex<bool>>);
impl Session {
    pub fn new() -> Self {
        Self(Arc::new(Mutex::new(true)))
    }
    pub fn cancel(&self) {
        *self.0.lock().unwrap() = false;
    }
    pub fn is_active(&self) -> bool {
        *self.0.lock().unwrap()
    }
    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    fn publish<T>(&self, f: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        let active = self.0.lock().unwrap();
        if !*active {
            return Err(io::ErrorKind::Interrupted.into());
        }
        f()
    }
    pub(crate) fn save_unique(&self, dir: &Path, stem: &str, bytes: &[u8]) -> io::Result<PathBuf> {
        let ext = image::guess_format(bytes)
            .ok()
            .and_then(|fmt| fmt.extensions_str().first().copied())
            .ok_or(io::ErrorKind::InvalidData)?;
        self.save_bytes(dir, stem, ext, bytes)
    }
    pub(crate) fn save_video(&self, dir: &Path, stem: &str, bytes: &[u8]) -> io::Result<PathBuf> {
        if !crate::video::is_mp4_video(bytes) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.save_bytes(dir, stem, "mp4", bytes)
    }
    fn save_bytes(&self, dir: &Path, stem: &str, ext: &str, bytes: &[u8]) -> io::Result<PathBuf> {
        if !self.is_active() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        std::fs::create_dir_all(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(bytes)?;
        for i in 0..10000 {
            let suffix = if i == 0 {
                String::new()
            } else {
                format!(" ({i})")
            };
            let path = dir.join(format!("{stem}{suffix}.{ext}"));
            match self.publish(|| Ok(tmp.persist_noclobber(&path)))? {
                Ok(_) => return Ok(path),
                Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => tmp = e.file,
                Err(e) => return Err(e.error),
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }
}

async fn decode(bytes: Vec<u8>) -> Option<(Vec<u8>, DynamicImage)> {
    tokio::task::spawn_blocking(move || {
        let img = images::decode_source(&bytes)?;
        Some((bytes, img))
    })
    .await
    .ok()?
}
async fn resolve<F: Future<Output = Option<Vec<u8>>>>(
    cached: Option<Vec<u8>>,
    fetch: impl FnOnce() -> F,
) -> Option<(Vec<u8>, DynamicImage)> {
    if let Some(bytes) = cached
        && let Some(pair) = decode(bytes).await
    {
        return Some(pair);
    }
    decode(fetch().await?).await
}

pub async fn run(
    http: reqwest::Client,
    target: PhotoTarget,
    action: Action,
    session: Session,
) -> Result<String, &'static str> {
    let (bytes, img) = if matches!(action, Action::DownloadVideo) {
        let url = target
            .video_url
            .as_deref()
            .ok_or(tr!("This post has no video"))?;
        let bytes = crate::video::download_original(url).await?;
        (bytes, None)
    } else {
        let path = images::cache_path(&target.url);
        let cached = tokio::task::spawn_blocking(move || {
            let mut b = Vec::new();
            std::fs::File::open(path)
                .ok()?
                .take(images::MAX_DOWNLOAD_BYTES as u64 + 1)
                .read_to_end(&mut b)
                .ok()?;
            Some(b)
        })
        .await
        .ok()
        .flatten();
        let (bytes, img) = resolve(cached, || async {
            images::download(&http, &target.url).await.ok()
        })
        .await
        .ok_or(tr!("Could not download or read photo"))?;
        (bytes, Some(img))
    };
    tokio::task::spawn_blocking(move || {
        if matches!(action, Action::Copy) {
            let img = img.ok_or(tr!("Could not read photo"))?;
            #[cfg(windows)]
            let data = dib(&img.into_rgba8());
            #[cfg(target_os = "macos")]
            let data = {
                let mut png = io::Cursor::new(Vec::new());
                img.write_to(&mut png, image::ImageFormat::Png)
                    .map_err(|_| tr!("Could not encode photo"))?;
                png.into_inner()
            };
            session
                .publish(|| copy(&data))
                .map_err(|_| tr!("Could not copy photo. Try again."))?;
            return Ok(tr!("Photo copied").into());
        }
        let dir = dirs::download_dir()
            .ok_or(tr!("Downloads folder not found"))?
            .join("Rocket");
        let id: String = target
            .uid
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(48)
            .collect();
        let stem = format!("Rocket-{id}");
        let path = if matches!(action, Action::DownloadVideo) {
            session.save_video(&dir, &stem, &bytes).map_err(|e| {
                if e.kind() == io::ErrorKind::InvalidData {
                    tr!("Invalid MP4 video")
                } else {
                    tr!("Could not save video to Downloads")
                }
            })?
        } else {
            session
                .save_unique(&dir, &stem, &bytes)
                .map_err(|_| tr!("Could not save photo to Downloads"))?
        };
        Ok(tr_format!(
            "Downloaded {}",
            "Đã tải {}",
            path.file_name().unwrap().to_string_lossy()
        ))
    })
    .await
    .map_err(|_| tr!("Could not process file"))?
}

// CF_DIB uses a BITMAPINFOHEADER and bottom-up BGRA scanlines.
fn dib(img: &RgbaImage) -> Vec<u8> {
    let mut data = Vec::with_capacity(40 + img.len());
    for word in [
        40,
        img.width(),
        img.height(),
        1 | (32 << 16),
        0,
        img.len() as u32,
        0,
        0,
        0,
        0,
    ] {
        data.extend(word.to_le_bytes());
    }
    for row in img.as_raw().chunks_exact(img.width() as usize * 4).rev() {
        for p in row.as_chunks::<4>().0 {
            data.extend([p[2], p[1], p[0], p[3]]);
        }
    }
    data
}
#[cfg(target_os = "macos")]
fn copy(data: &[u8]) -> io::Result<()> {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypePNG};
    use objc2_foundation::NSData;

    objc2::rc::autoreleasepool(|_| {
        let png = NSData::with_bytes(data);
        let board = NSPasteboard::generalPasteboard();
        board.clearContents();
        // AppKit provides this immutable pasteboard type for the process lifetime.
        if board.setData_forType(Some(&png), unsafe { NSPasteboardTypePNG }) {
            Ok(())
        } else {
            Err(io::Error::other("pasteboard rejected PNG"))
        }
    })
}

#[cfg(windows)]
fn copy(data: &[u8]) -> io::Result<()> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::GlobalFree,
        System::{DataExchange::*, Memory::*},
        UI::WindowsAndMessaging::*,
    };
    const CF_DIB: u32 = 8;
    // SAFETY: the temporary message-only owner lives on this thread. Ownership of
    // the unlocked movable block transfers only on a successful SetClipboardData.
    unsafe {
        let owner = CreateWindowExW(
            0,
            windows_sys::w!("STATIC"),
            null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            null_mut(),
            null_mut(),
            null(),
        );
        if owner.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mem = GlobalAlloc(GMEM_MOVEABLE, data.len());
        let result = (|| {
            if mem.is_null() {
                return Err(io::Error::last_os_error());
            }
            let dest = GlobalLock(mem);
            if dest.is_null() {
                return Err(io::Error::last_os_error());
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), dest.cast(), data.len());
            GlobalUnlock(mem);
            if OpenClipboard(owner) == 0 {
                return Err(io::Error::last_os_error());
            }
            let result = if EmptyClipboard() == 0 || SetClipboardData(CF_DIB, mem).is_null() {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            };
            CloseClipboard();
            result
        })();
        if result.is_err() && !mem.is_null() {
            GlobalFree(mem);
        }
        DestroyWindow(owner);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn png() -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(3, 2)
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }
    #[test]
    fn export_expired_session() {
        let old = Session::new();
        let pending = old.clone();
        old.cancel();
        let next = Session::new();
        assert!(!old.is_active());
        assert!(next.is_active());
        let mut written = false;
        assert!(
            pending
                .publish(|| {
                    written = true;
                    Ok(())
                })
                .is_err()
        );
        assert!(!written);
    }
    #[test]
    fn export_unique() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = png();
        let session = Session::new();
        let a = session.save_unique(dir.path(), "photo", &bytes).unwrap();
        let b = session.save_unique(dir.path(), "photo", &bytes).unwrap();
        assert_ne!(a, b);
        assert_eq!(std::fs::read(a).unwrap(), bytes);
        assert_eq!(b.extension().unwrap(), "png");
        session.cancel();
        assert!(session.save_unique(dir.path(), "late", &bytes).is_err());
        assert_eq!(dir.path().read_dir().unwrap().count(), 2);
    }
    #[tokio::test(flavor = "current_thread")]
    async fn export_cache() {
        let mut calls = 0;
        let bytes = png();
        let (original, img) = resolve(Some(vec![0]), || {
            calls += 1;
            std::future::ready(Some(bytes.clone()))
        })
        .await
        .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(original, bytes);
        assert_eq!((img.width(), img.height()), (3, 2));
        assert!(
            resolve(Some(bytes), || async { panic!("cache miss") })
                .await
                .is_some()
        );
        assert!(resolve(None, || async { Some(vec![0]) }).await.is_none());
    }
    #[test]
    fn export_dib() {
        let img = image::RgbaImage::from_raw(1, 2, vec![1, 2, 3, 255, 4, 5, 6, 255]).unwrap();
        assert_eq!(&dib(&img)[40..], &[6, 5, 4, 255, 3, 2, 1, 255]);
    }
}
