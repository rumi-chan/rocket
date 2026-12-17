//! Video only. The UI owns the latest frame; dropping the receiver stops capture.
use super::*;
use std::sync::mpsc;
#[cfg(windows)]
use std::sync::mpsc::TrySendError;
#[cfg(windows)]
use windows::{
    Media::{
        Capture::{Frames::*, *},
        MediaProperties::MediaEncodingSubtypes,
    },
    Storage::Streams::{Buffer, DataReader},
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::Result as WinResult,
};

type Frame = (DynamicImage, cpui::Bitmap);
pub(super) struct Camera {
    rx: mpsc::Receiver<Frame>,
    frame: Option<Frame>,
    stop: Arc<AtomicBool>,
}
use std::sync::atomic::{AtomicBool, Ordering};

impl Drop for Camera {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Camera {
    #[cfg(test)]
    pub(super) fn fixture(img: DynamicImage) -> (Self, mpsc::SyncSender<Frame>) {
        let (tx, rx) = mpsc::sync_channel(1);
        let b =
            cpui::Bitmap::from_rgba(img.width(), img.height(), img.to_rgba8().into_raw()).unwrap();
        (
            Self {
                rx,
                frame: Some((img, b)),
                stop: Arc::new(AtomicBool::new(false)),
            },
            tx,
        )
    }
    #[cfg(windows)]
    pub fn start() -> Option<Self> {
        let (tx, rx) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::spawn(move || {
            // New dedicated MTA thread. Drop every WinRT object before uninitializing.
            if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_ok() {
                let _ = stream(tx, &flag);
                unsafe { RoUninitialize() };
            }
        });
        Some(Self {
            rx,
            frame: None,
            stop,
        })
    }
    #[cfg(target_os = "macos")]
    pub fn start() -> Option<Self> {
        None
    }

    pub fn poll(&mut self, ui: &mut Ui<'_>) -> Result<(), ()> {
        ui.request_repaint_after(Duration::from_millis(50));
        match self.rx.try_recv() {
            Ok(frame) => self.frame = Some(frame),
            Err(mpsc::TryRecvError::Disconnected) => return Err(()),
            _ => {}
        }
        Ok(())
    }
    pub fn preview(&self) -> Option<&cpui::Bitmap> {
        self.frame.as_ref().map(|f| &f.1)
    }
    pub fn capture(&mut self) -> Option<DynamicImage> {
        self.frame.take().map(|f| f.0)
    }
}

#[cfg(windows)]
fn stream(tx: mpsc::SyncSender<Frame>, stop: &AtomicBool) -> WinResult<()> {
    let settings = MediaCaptureInitializationSettings::new()?;
    settings.SetStreamingCaptureMode(StreamingCaptureMode::Video)?;
    settings.SetMemoryPreference(MediaCaptureMemoryPreference::Cpu)?;
    let capture = MediaCapture::new()?;
    capture.InitializeWithSettingsAsync(&settings)?.join()?;
    if stop.load(Ordering::Acquire) {
        return capture.Close();
    }
    let mut color = None;
    for pair in capture.FrameSources()? {
        let src = pair.Value()?;
        let info = src.Info()?;
        if info.SourceKind()? == MediaFrameSourceKind::Color {
            let kind = info.MediaStreamType()?;
            if kind == MediaStreamType::VideoPreview {
                color = Some(src);
                break;
            }
            if kind == MediaStreamType::VideoRecord {
                color = Some(src)
            }
        }
    }
    let Some(src) = color else {
        return capture.Close();
    };
    let reader = capture
        .CreateFrameReaderWithSubtypeAsync(&src, &MediaEncodingSubtypes::Bgra8()?)?
        .join()?;
    if reader.StartAsync()?.join()? == MediaFrameReaderStartStatus::Success {
        let mut last = Instant::now();
        while !stop.load(Ordering::Acquire) && last.elapsed() < Duration::from_secs(6) {
            if let Ok(frame) = reader.TryAcquireLatestFrame() {
                let image = read(&frame);
                frame.Close()?;
                if let Ok(Some(f)) = image {
                    last = Instant::now();
                    if matches!(tx.try_send(f), Err(TrySendError::Disconnected(_))) {
                        break;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(66));
        }
        reader.StopAsync()?.join()?;
    }
    reader.Close()?;
    capture.Close()
}

#[cfg(windows)]
fn read(frame: &MediaFrameReference) -> WinResult<Option<Frame>> {
    let bitmap = frame.VideoMediaFrame()?.SoftwareBitmap()?;
    let (w, h) = (bitmap.PixelWidth()? as u32, bitmap.PixelHeight()? as u32);
    if w == 0 || h == 0 || w > 4096 || h > 4096 {
        return Ok(None);
    }
    let len = w * h * 4;
    let buf = Buffer::Create(len)?;
    bitmap.CopyToBuffer(&buf)?;
    let mut bytes = vec![0; len as usize];
    DataReader::FromBuffer(&buf)?.ReadBytes(&mut bytes)?;
    for p in bytes.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
        p[3] = 255;
    }
    let Some(rgba) = image::RgbaImage::from_raw(w, h, bytes) else {
        return Ok(None);
    };
    let img = DynamicImage::ImageRgba8(rgba);
    let s = w.min(h);
    let preview = img.crop_imm((w - s) / 2, (h - s) / 2, s, s).into_rgba8();
    Ok(cpui::Bitmap::from_rgba(s, s, preview.into_raw()).map(|b| (img, b)))
}
