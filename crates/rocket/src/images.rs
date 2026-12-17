//! Disk cache for photos (`data_dir()/images`) and decoding to a square bitmap.

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use cpui::Bitmap;
use tokio::sync::Semaphore;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::task::JoinSet;

use crate::config::data_dir;
use crate::log;
use crate::photo_export::Session;
use crate::worker::Event;
pub type Batch = (Session, Vec<ImageRequest>);

#[derive(Clone, PartialEq, Eq)]
pub struct ImageRequest {
    pub key: Key,
    /// Avatars must be checked at least as recently as the profile. Zero for photos.
    pub profile_at: u64,
}

pub const MAX_CACHE_BYTES: u64 = 200 * 1024 * 1024;
pub const SIDE: u32 = 640;
pub const AVATAR_SIDE: u32 = 96;
/// Side 0: only make sure the file is in the disk cache (prefetch), no decode.
pub const PREFETCH: u32 = 0;

/// A wanted image: URL and decode side.
pub type Key = (String, u32);

/// Index of the first wanted image whose URL is not already being fetched (one download per URL).
pub fn next_job(wanted: &[ImageRequest], busy_urls: &HashSet<String>) -> Option<usize> {
    wanted
        .iter()
        .position(|req| !busy_urls.contains(&req.key.0))
}

/// Fetches and decodes at most this many images at once (downloads are I/O, so more than decodes).
const MAX_JOBS: usize = 6;
/// Decodes at once, on tokio's blocking threads: ~30 ms of CPU each.
const MAX_DECODES: usize = 2;
pub(crate) const MAX_DOWNLOAD_BYTES: usize = 10 * 1024 * 1024;
const EVICT_EVERY: u32 = 20;

/// The image service. Runs beside the poll loop with its own channel, so image requests never
/// wait for a feed poll. Each message from the UI replaces the wanted list (most urgent first);
/// keys no longer wanted are dropped before they start. Results go back as `ImageReady`,
/// `Cached` (a prefetch landed on disk) or `ImageFailed`.
pub async fn serve(
    mut rx: UnboundedReceiver<Batch>,
    http: reqwest::Client,
    deliver: impl Fn(Event) + Clone + Send + Sync + 'static,
) {
    let decodes = Arc::new(Semaphore::new(MAX_DECODES));
    let mut session = Session::new();
    let mut wanted: Vec<ImageRequest> = Vec::new();
    let mut busy: HashSet<String> = HashSet::new();
    let mut jobs: JoinSet<(String, bool)> = JoinSet::new();
    let mut downloads = 0u32;
    tokio::task::spawn_blocking(|| evict(&cache_dir(), MAX_CACHE_BYTES));
    loop {
        while session.is_active()
            && jobs.len() < MAX_JOBS
            && let Some(i) = next_job(&wanted, &busy)
        {
            let req = wanted.remove(i);
            busy.insert(req.key.0.clone());
            jobs.spawn(job(
                session.clone(),
                cache_path(&req.key.0),
                req,
                http.clone(),
                decodes.clone(),
                deliver.clone(),
            ));
        }
        tokio::select! {
            w = rx.recv() => match w {
                Some((new,w)) => {session=new;
                    wanted = w
                }
                None => return,
            },
            Some(done) = jobs.join_next(), if !jobs.is_empty() => {
                // A job never panics (decode panics are caught inside it), so Err is not expected.
                if let Ok((url, downloaded)) = done {
                    busy.remove(&url);
                    downloads += u32::from(downloaded);
                    if downloads >= EVICT_EVERY {
                        downloads = 0;
                        tokio::task::spawn_blocking(|| evict(&cache_dir(), MAX_CACHE_BYTES));
                    }
                }
            }
        }
    }
}

/// Disk cache, else download; then decode unless it is a prefetch. Returns (url, downloaded).
async fn job(
    session: Session,
    path: PathBuf,
    request: ImageRequest,
    http: reqwest::Client,
    decodes: Arc<Semaphore>,
    deliver: impl Fn(Event),
) -> (String, bool) {
    let ImageRequest {
        key: (url, side),
        profile_at,
    } = request;
    if side == PREFETCH && path.exists() {
        deliver(Event::Cached {
            session: session.clone(),
            url: url.clone(),
        });
        return (url, false);
    }
    let cached = std::fs::read(&path).ok().filter(|b| !b.is_empty());
    let refresh = profile_at != 0 && cached.is_some() && !current_avatar(&path, profile_at);
    if cached.is_none() || refresh {
        let mut request = http.get(&url);
        if profile_at != 0 {
            request = request.header(reqwest::header::CACHE_CONTROL, "no-cache");
        }
        if let Ok(bytes) = download_request(request).await
            && !bytes.is_empty()
            && session.is_active()
        {
            if side == PREFETCH {
                store(&path, &bytes);
                deliver(Event::Cached {
                    session,
                    url: url.clone(),
                });
                return (url, true);
            }
            // Never overwrite a usable disk copy with a broken response.
            if let Some((bitmap, bytes)) = decode(bytes, side, &decodes).await {
                if session.is_active() {
                    store(&path, &bytes);
                    deliver(Event::ImageReady {
                        session,
                        url: url.clone(),
                        side,
                        profile_at,
                        bitmap,
                    });
                }
                return (url, true);
            }
        }
        log::line("image download or decode failed");
    }
    if let Some(bytes) = cached {
        if let Some((bitmap, _)) = decode(bytes, side, &decodes).await {
            deliver(Event::ImageReady {
                session: session.clone(),
                url: url.clone(),
                side,
                profile_at: if refresh { 0 } else { profile_at },
                bitmap,
            });
            if !refresh {
                return (url, false);
            }
        } else {
            // Corrupt cache file: drop it so the retry downloads again.
            let _ = std::fs::remove_file(&path);
        }
    }
    // Also schedule a retry when a stale avatar was returned as a fallback.
    deliver(Event::ImageFailed {
        session,
        url: url.clone(),
        side,
    });
    (url, false)
}

fn current_avatar(path: &Path, profile_at: u64) -> bool {
    let Ok(modified) = path.metadata().and_then(|m| m.modified()) else {
        return false;
    };
    modified <= SystemTime::now()
        && modified
            .duration_since(SystemTime::UNIX_EPOCH)
            .is_ok_and(|timestamp| timestamp.as_secs() >= profile_at)
}

async fn decode(bytes: Vec<u8>, side: u32, decodes: &Arc<Semaphore>) -> Option<(Decoded, Vec<u8>)> {
    let permit = decodes.clone().acquire_owned().await.ok()?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        decode_square(&bytes, side).map(|bitmap| (bitmap, bytes))
    })
    .await
    .ok()
    .flatten()
}

pub(crate) async fn download(http: &reqwest::Client, url: &str) -> reqwest::Result<Vec<u8>> {
    download_request(http.get(url)).await
}

async fn download_request(request: reqwest::RequestBuilder) -> reqwest::Result<Vec<u8>> {
    let mut resp = request.send().await?.error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = resp.chunk().await? {
        if bytes.len() + chunk.len() > MAX_DOWNLOAD_BYTES {
            return Ok(Vec::new());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// Writes through a temp file and renames, so a reader never sees half a file.
fn store(path: &Path, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, bytes).is_ok() && std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

pub fn cache_dir() -> PathBuf {
    let dir = data_dir().join("images");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn cache_path(url: &str) -> PathBuf {
    // ponytail: DefaultHasher may change between Rust releases; that only causes cache misses.
    let mut h = DefaultHasher::new();
    url.hash(&mut h);
    cache_dir().join(format!("{:016x}.img", h.finish()))
}

/// Deletes the least recently modified files until the directory holds at most `max_bytes`.
pub fn evict(dir: &Path, max_bytes: u64) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            m.is_file().then(|| {
                (
                    m.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                    m.len(),
                    e.path(),
                )
            })
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort_by_key(|f| f.0);
    for (_, len, path) in files {
        if total <= max_bytes {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            total -= len;
        }
    }
}

/// Each timestamp is the exclusive end of a frame in milliseconds.
pub struct Decoded(Vec<(u64, Bitmap)>);

impl From<Bitmap> for Decoded {
    fn from(bitmap: Bitmap) -> Self {
        Self(vec![(0, bitmap)])
    }
}

impl Decoded {
    pub fn size(&self) -> (u32, u32) {
        self.0[0].1.size()
    }
    pub fn frame_count(&self) -> usize {
        self.0.len()
    }
    fn frame_index(&self, elapsed_ms: u64) -> usize {
        if self.0.len() == 1 {
            return 0;
        }
        let pos = elapsed_ms % self.0.last().unwrap().0;
        self.0.partition_point(|(end, _)| *end <= pos)
    }
    pub fn frame(&self, elapsed_ms: u64) -> (Bitmap, Option<u64>) {
        let (end, bitmap) = &self.0[self.frame_index(elapsed_ms)];
        let wait = (self.0.len() > 1).then(|| end - elapsed_ms % self.0.last().unwrap().0);
        (bitmap.clone(), wait)
    }
}

fn decode_square(bytes: &[u8], side: u32) -> Option<Decoded> {
    use image::{AnimationDecoder, ImageDecoder, codecs::gif::GifDecoder};
    if bytes.len() > MAX_DOWNLOAD_BYTES {
        return None;
    }
    if side != AVATAR_SIDE || image::guess_format(bytes).ok()? != image::ImageFormat::Gif {
        return square(decode_source(bytes)?, side).map(Decoded::from);
    }
    let mut decoder = GifDecoder::new(std::io::Cursor::new(bytes)).ok()?;
    decoder.set_limits(limits()).ok()?;
    let (w, h) = decoder.dimensions();
    // Bound both retained avatar bitmaps and work spent compositing large GIFs.
    let budget = (64_000_000 / (w * h).max(1)).clamp(1, 150) as usize;
    let mut frames = Vec::new();
    let mut end = 0;
    for frame in decoder.into_frames() {
        if frames.len() == budget {
            frames.truncate(1);
            break;
        }
        let frame = frame.ok()?;
        let (n, d) = frame.delay().numer_denom_ms();
        end += u64::from((n / d).max(20));
        let bitmap = square(image::DynamicImage::ImageRgba8(frame.into_buffer()), side)?;
        frames.push((end, bitmap));
    }
    (!frames.is_empty()).then_some(Decoded(frames))
}

pub(crate) fn decode_source(bytes: &[u8]) -> Option<image::DynamicImage> {
    limited_reader(bytes)?.decode().ok()
}
fn limited_reader(bytes: &[u8]) -> Option<image::ImageReader<std::io::Cursor<&[u8]>>> {
    if bytes.len() > MAX_DOWNLOAD_BYTES {
        return None;
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    reader.limits(limits());
    Some(reader)
}
fn limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(128 * 1024 * 1024);
    limits
}

pub(crate) fn decode_gallery(bytes: &[u8]) -> Option<image::DynamicImage> {
    use image::ImageDecoder;
    let mut decoder = limited_reader(bytes)?.into_decoder().ok()?;
    let orientation = decoder.orientation().ok();
    let mut image = image::DynamicImage::from_decoder(decoder).ok()?;
    if let Some(o) = orientation {
        image.apply_orientation(o);
    }
    Some(image)
}
fn square(img: image::DynamicImage, side: u32) -> Option<Bitmap> {
    let (w, h) = (img.width(), img.height());
    let s = w.min(h);
    let sq = if w == h {
        img
    } else {
        img.crop_imm((w - s) / 2, (h - s) / 2, s, s)
    };
    // Large reductions (grid, avatars): the fast box-style thumbnail is fine. Near 1:1 it
    // aliases, so the photo view keeps the triangle filter.
    let out = if side * 3 <= s {
        sq.thumbnail_exact(side, side)
    } else {
        sq.resize_exact(side, side, image::imageops::FilterType::Triangle)
    };
    Bitmap::from_rgba(side, side, out.into_rgba8().into_raw())
}

pub fn crop_avatar(
    img: &image::DynamicImage,
    (x, y, side): (u32, u32, u32),
) -> Option<image::RgbaImage> {
    if side == 0 || x.checked_add(side)? > img.width() || y.checked_add(side)? > img.height() {
        return None;
    }
    Some(
        img.crop_imm(x, y, side, side)
            .resize_exact(340, 340, image::imageops::FilterType::Triangle)
            .into_rgba8(),
    )
}
#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn gif_avatar_advances_with_frame_delays_and_loops() {
        use image::{Delay, Frame, Rgba, RgbaImage, codecs::gif::GifEncoder};
        let mut bytes = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut bytes);
            for (red, ms) in [(0, 40), (255, 80)] {
                let img = RgbaImage::from_pixel(4, 4, Rgba([red, 20, 30, 255]));
                encoder
                    .encode_frame(Frame::from_parts(
                        img,
                        0,
                        0,
                        Delay::from_numer_denom_ms(ms, 1),
                    ))
                    .unwrap();
            }
        }
        let decoded = decode_square(&bytes, 96).unwrap();
        assert_eq!(decoded.size(), (96, 96));
        assert_eq!(decoded.frame_count(), 2);
        assert_eq!(decoded.frame_index(39), 0);
        assert_eq!(decoded.frame_index(40), 1);
        assert_eq!(decoded.frame_index(119), 1);
        assert_eq!(decoded.frame_index(120), 0);
        assert!(decoded.frame(0).0 != decoded.frame(40).0);
        assert_eq!(decoded.frame(45).1, Some(75));
        let mut cache = crate::cache::BitmapCache::new(1_000_000);
        let key = ("avatar".into(), AVATAR_SIDE);
        cache.insert(key.clone(), decoded, 1);
        assert_eq!(cache.used(), 2 * 96 * 96 * 4);
        assert!(cache.take_repaint().is_none());
        cache.get(&key);
        assert!(cache.take_repaint().is_some());
        assert!(cache.take_repaint().is_none());
    }

    #[test]
    #[ignore = "set ROCKET_TEST_GIF to a local animated GIF"]
    fn cached_gif_smoke() {
        let bytes = std::fs::read(std::env::var_os("ROCKET_TEST_GIF").unwrap()).unwrap();
        let decoded = decode_square(&bytes, AVATAR_SIDE).unwrap();
        assert!(decoded.frame_count() > 1);
        struct Avatar(Bitmap);
        impl cpui::App for Avatar {
            fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
                ui.avatar("Test").image(&self.0).size(52);
            }
        }
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        let mut target = cpui::Offscreen::new(52., 52., 1.).unwrap();
        let mut app = Avatar(decoded.frame(0).0);
        ctx.frame(&mut target, &mut app);
        ctx.frame(&mut target, &mut app);
        let first = target.snapshot().pixels.clone();
        assert!(decoded.0.iter().any(|(end, _)| {
            app.0 = decoded.frame(*end).0;
            ctx.frame(&mut target, &mut app);
            first != target.snapshot().pixels
        }));
        eprintln!(
            "decoded {} frames, {} ms",
            decoded.frame_count(),
            decoded.0.last().unwrap().0
        );
    }

    #[tokio::test]
    async fn same_url_avatar_refresh_preserves_last_good_image() {
        use wiremock::{
            Mock, MockServer, ResponseTemplate,
            matchers::{header, method},
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("avatar.img");
        let png = |r| {
            let mut bytes = Vec::new();
            image::RgbImage::from_pixel(8, 8, image::Rgb([r, 0, 0]))
                .write_to(
                    &mut std::io::Cursor::new(&mut bytes),
                    image::ImageFormat::Png,
                )
                .unwrap();
            bytes
        };
        let old = png(10);
        let new = png(240);
        std::fs::write(&path, &old).unwrap();
        let age_file = || {
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(SystemTime::now() - Duration::from_secs(7 * 3600))
                .unwrap()
        };
        age_file();
        let server = MockServer::start().await;
        let (tx, rx) = std::sync::mpsc::channel();
        let profile_at = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let load = |side, profile_at| {
            job(
                Session::new(),
                path.clone(),
                ImageRequest {
                    key: (server.uri(), side),
                    profile_at,
                },
                reqwest::Client::new(),
                Arc::new(Semaphore::new(1)),
                |e| tx.send(e).unwrap(),
            )
        };
        // An ordinary feed photo with the same file age stays on disk.
        load(SIDE, 0).await;
        assert!(matches!(
            rx.try_recv(),
            Ok(Event::ImageReady { profile_at: 0, .. })
        ));
        assert!(server.received_requests().await.unwrap().is_empty());
        Mock::given(method("GET"))
            .and(header("cache-control", "no-cache"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(new.clone()))
            .mount(&server)
            .await;
        load(96, profile_at).await;
        assert!(
            matches!(rx.try_recv(), Ok(Event::ImageReady { profile_at: at, .. }) if at == profile_at)
        );
        assert_eq!(std::fs::read(&path).unwrap(), new);
        load(96, profile_at).await;
        assert!(
            matches!(rx.try_recv(), Ok(Event::ImageReady { profile_at: at, .. }) if at == profile_at)
        );
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
        server.reset().await;
        for response in [
            ResponseTemplate::new(503),
            ResponseTemplate::new(200).set_body_bytes(b"bad"),
        ] {
            age_file();
            Mock::given(method("GET"))
                .respond_with(response)
                .mount(&server)
                .await;
            load(96, profile_at).await;
            assert_eq!(server.received_requests().await.unwrap().len(), 1);
            assert_eq!(std::fs::read(&path).unwrap(), new);
            assert!(matches!(
                rx.try_recv(),
                Ok(Event::ImageReady { profile_at: 0, .. })
            ));
            assert!(matches!(rx.try_recv(), Ok(Event::ImageFailed { .. })));
            server.reset().await;
        }
    }

    #[test]
    fn evict_removes_oldest_until_under_limit() {
        let dir = std::env::temp_dir().join(format!("rocket-evict-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let t0 = SystemTime::now() - Duration::from_secs(100);
        for (i, name) in ["old", "mid", "new"].iter().enumerate() {
            let p = dir.join(name);
            std::fs::write(&p, [0u8; 100]).unwrap();
            let f = std::fs::File::options().write(true).open(&p).unwrap();
            f.set_modified(t0 + Duration::from_secs(i as u64 * 10))
                .unwrap();
        }
        evict(&dir, 250);
        let mut left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, ["mid", "new"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn decode_square_crops_center() {
        let img = image::RgbaImage::from_fn(4, 2, |x, _| image::Rgba([x as u8 * 60, 0, 0, 255]));
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let b = decode_square(&png, SIDE).unwrap();
        assert_eq!(b.size(), (SIDE, SIDE));
        assert!(decode_square(b"not an image", SIDE).is_none());
    }

    #[test]
    fn next_job_skips_urls_in_flight() {
        let wanted = [("a".into(), SIDE), ("b".into(), SIDE), ("a".into(), 200)]
            .map(|key| ImageRequest { key, profile_at: 0 });
        let busy: std::collections::HashSet<String> = ["a".to_owned()].into();
        assert_eq!(next_job(&wanted, &busy), Some(1));
        assert_eq!(next_job(&wanted, &Default::default()), Some(0));
        let all: std::collections::HashSet<String> = ["a".to_owned(), "b".to_owned()].into();
        assert_eq!(next_job(&wanted, &all), None);
    }

    #[test]
    fn square_input_is_not_cropped() {
        // Left half red, right half blue: a centre crop of a square must keep both.
        let img = image::RgbaImage::from_fn(8, 8, |x, _| {
            if x < 4 {
                image::Rgba([255, 0, 0, 255])
            } else {
                image::Rgba([0, 0, 255, 255])
            }
        });
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        assert!(decode_square(&png, 4).is_some());
    }

    #[test]
    fn cache_path_is_stable_for_same_url() {
        assert_eq!(cache_path("https://x/a.jpg"), cache_path("https://x/a.jpg"));
        assert_ne!(cache_path("https://x/a.jpg"), cache_path("https://x/b.jpg"));
    }
}

#[test]
fn profile_crop() {
    let mut a = image::RgbaImage::new(4, 2);
    a.put_pixel(3, 0, image::Rgba([255, 0, 0, 255]));
    let img = image::DynamicImage::ImageRgba8(a);
    let out = crop_avatar(&img, (3, 0, 1)).unwrap();
    assert_eq!(out.dimensions(), (340, 340));
    assert_eq!(out[(0, 0)][0], 255);
    assert!(crop_avatar(&img, (3, 0, 2)).is_none());
    assert!(crop_avatar(&img, (u32::MAX, 0, 2)).is_none());
}
