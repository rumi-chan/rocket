use super::{download, mp4, valid_url};
use crossbeam_channel as channel;
use std::time::{Duration, Instant};
use windows::{
    Foundation::{TypedEventHandler, Uri},
    Graphics::DirectX::Direct3D11::IDirect3DSurface,
    Media::{
        Core::MediaSource,
        Playback::{MediaPlaybackItem, MediaPlayer},
    },
    Win32::{
        Foundation::{E_FAIL, HMODULE},
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP},
            Direct3D11::*,
            Dxgi::{Common::*, IDXGISurface},
        },
        System::WinRT::{
            Direct3D11::CreateDirect3D11SurfaceFromDXGISurface, RO_INIT_MULTITHREADED,
            RoInitialize, RoUninitialize,
        },
    },
    core::{HSTRING, Interface, Result},
};

pub enum Control {
    Pause(bool),
    Mute(bool),
}

pub struct Stream {
    /// Dropping the stream interrupts an in-flight HTTPS request.
    pub(crate) _cancel: tokio::sync::oneshot::Sender<()>,
    pub controls: channel::Sender<Control>,
    pub frames: channel::Receiver<cpui::Bitmap>,
}

impl Stream {
    pub fn open(url: &str, wake: cpui::Waker) -> Option<Self> {
        valid_url(url).then(|| Self::spawn(url.to_owned(), wake))
    }
    fn spawn(url: String, wake: cpui::Waker) -> Self {
        let (controls, rx) = channel::unbounded();
        let (tx, frames) = channel::bounded(1);
        let pending = frames.clone();
        let (_cancel, mut cancel) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let data = prepare(&url, &mut cancel);
            if cancel
                .try_recv()
                .is_err_and(|e| e == tokio::sync::oneshot::error::TryRecvError::Closed)
            {
                return;
            }
            // This worker owns the apartment, player and D3D resources until the UI drops its sender.
            if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_ok() {
                if let Err(e) = playback(&url, data, rx, &tx, &pending, &wake) {
                    crate::log::line(&format!("video playback failed: {:?}", e.code()));
                    #[cfg(test)]
                    eprintln!("video playback failed: {e:?}");
                }
                unsafe { RoUninitialize() };
            }
            drop(tx);
            wake.wake();
        });
        Self {
            controls,
            frames,
            _cancel,
        }
    }
}

const MAX_CLIP_BYTES: usize = 16 * 1024 * 1024;

fn prepare(url: &str, cancel: &mut tokio::sync::oneshot::Receiver<()>) -> Option<Vec<u8>> {
    #[cfg(test)]
    if url.starts_with("file:") {
        let path = reqwest::Url::parse(url).ok()?.to_file_path().ok()?;
        return std::fs::read(path).ok();
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    runtime.block_on(async {
        tokio::select! {
            biased;
            _ = cancel => None,
            data = download(url, MAX_CLIP_BYTES,Duration::from_secs(15)) => data.ok(),
        }
    })
}

fn memory_source(data: &[u8]) -> Result<MediaSource> {
    use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&stream.GetOutputStreamAt(0)?)?;
    writer.WriteBytes(data)?;
    if writer.StoreAsync()?.join()? as usize != data.len() {
        return Err(E_FAIL.into());
    }
    writer.DetachStream()?;
    stream.Seek(0)?;
    MediaSource::CreateFromStream(&stream, &HSTRING::from("video/mp4"))
}

fn open_item(url: &str, mut data: Option<Vec<u8>>) -> Result<(MediaSource, Option<mp4::Timing>)> {
    if let Some(bytes) = data.as_mut()
        && bytes.get(4..8) == Some(b"ftyp")
    {
        let timing = mp4::normalize(bytes);
        if let Ok(source) = memory_source(bytes) {
            return Ok((source, timing));
        }
    }
    Ok((
        MediaSource::CreateFromUri(&Uri::CreateUri(&HSTRING::from(url))?)?,
        None,
    ))
}

struct Player(MediaPlayer);
impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.0.Close();
    }
}

fn playback(
    url: &str,
    data: Option<Vec<u8>>,
    controls: channel::Receiver<Control>,
    tx: &channel::Sender<cpui::Bitmap>,
    pending: &channel::Receiver<cpui::Bitmap>,
    wake: &cpui::Waker,
) -> Result<()> {
    let (source, timing) = open_item(url, data)?;
    #[cfg(test)]
    if std::env::var_os("ROCKET_LOOP_TRACE").is_some() {
        eprintln!("normalized={}", timing.is_some());
    }
    let owner = Player(MediaPlayer::new()?);
    let player = &owner.0;
    player.CommandManager()?.SetIsEnabled(false)?;
    player.SetAutoPlay(false)?;
    player.SetIsMuted(true)?;
    player.SetIsLoopingEnabled(true)?;
    player.SetIsVideoFrameServerEnabled(true)?;
    // Coalesce frame callbacks while copying, but never lose a failure or a control.
    let (ready, frames) = channel::bounded(1);
    let (failed, errors) = channel::bounded(1);
    player.VideoFrameAvailable(&TypedEventHandler::new(move |_, _| {
        let _ = ready.try_send(());
        Ok(())
    }))?;
    player.MediaFailed(&TypedEventHandler::new(move |_, _| {
        let _ = failed.try_send(());
        Ok(())
    }))?;
    use windows::Foundation::TimeSpan;
    let item = if let Some((start, duration)) = timing.and_then(|t| t.window) {
        Some(MediaPlaybackItem::CreateWithStartTimeAndDurationLimit(
            &source,
            TimeSpan { Duration: start },
            TimeSpan { Duration: duration },
        )?)
    } else {
        None
    };
    if let Some(i) = &item {
        player.SetSource(i)?;
    } else {
        player.SetSource(&source)?;
    }
    player.Play()?;
    let session = player.PlaybackSession()?;
    let mut target: Option<Target> = None;
    let mut paused = false;
    const TIMEOUT: Duration = Duration::from_secs(20);
    let mut deadline = Instant::now() + TIMEOUT;
    #[cfg(test)]
    let trace_start = Instant::now();
    #[cfg(test)]
    let trace = std::env::var_os("ROCKET_LOOP_TRACE").is_some();
    let never = channel::never();
    loop {
        let timer = if paused {
            channel::never()
        } else {
            channel::at(deadline)
        };
        let available = if paused { &never } else { &frames };
        channel::select_biased! {
            recv(controls) -> msg => {
                match msg {
                    Ok(Control::Pause(on)) => {
                        paused = on;
                        if on {
                            player.Pause()?;
                        } else {
                            player.Play()?;
                            deadline = Instant::now() + TIMEOUT;
                        }
                    }
                    Ok(Control::Mute(on)) => player.SetIsMuted(on)?,
                    Err(_) => return Ok(()),
                }
                continue;
            },
            recv(errors) -> _ => return Err(E_FAIL.into()),
            recv(timer) -> _ => return Err(E_FAIL.into()),
            recv(available) -> event => event.map_err(|_| E_FAIL)?,
        }
        let size = (session.NaturalVideoWidth()?, session.NaturalVideoHeight()?);
        if size.0 == 0 || size.1 == 0 {
            continue;
        }
        if target.as_ref().is_none_or(|t| t.size != size) {
            target = Some(surface(size.0, size.1)?);
        }
        let t = target.as_ref().unwrap();
        player.CopyFrameToVideoSurface(&t.surface)?;
        #[cfg(test)]
        if trace {
            eprintln!(
                "t={} pos={} duration={}",
                trace_start.elapsed().as_millis(),
                session.Position()?.Duration / 10000,
                session.NaturalDuration()?.Duration / 10000
            );
        }
        publish(tx, pending, t.read()?);
        wake.wake();
        deadline = Instant::now() + TIMEOUT;
    }
}

// Sole producer. If the UI won the race to take the old frame the slot is already free.
fn publish(
    tx: &channel::Sender<cpui::Bitmap>,
    pending: &channel::Receiver<cpui::Bitmap>,
    frame: cpui::Bitmap,
) {
    if let Err(channel::TrySendError::Full(frame)) = tx.try_send(frame) {
        let _ = pending.try_recv();
        let _ = tx.try_send(frame);
    }
}

struct Target {
    size: (u32, u32),
    surface: IDirect3DSurface,
    texture: ID3D11Texture2D,
    staging: ID3D11Texture2D,
    context: ID3D11DeviceContext,
    crop: D3D11_BOX,
}

fn surface(w: u32, h: u32) -> Result<Target> {
    let scale = (640. / w.min(h) as f64)
        .min(1280. / w.max(h) as f64)
        .min(1.);
    let desc = D3D11_TEXTURE2D_DESC {
        Width: (w as f64 * scale).round().max(1.) as u32,
        Height: (h as f64 * scale).round().max(1.) as u32,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
        ..Default::default()
    };
    // The descriptor has one mip, one surface, and no caller-provided pixel memory.
    unsafe {
        let mut device = None;
        for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
            if D3D11CreateDevice(
                None,
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
            .is_ok()
            {
                break;
            }
        }
        let mut texture = None;
        let device = device.ok_or(E_FAIL)?;
        device.CreateTexture2D(&desc, None, Some(&mut texture))?;
        let texture = texture.ok_or(E_FAIL)?;
        let dxgi: IDXGISurface = texture.cast()?;
        let surface = CreateDirect3D11SurfaceFromDXGISurface(&dxgi)?.cast()?;
        let side = desc.Width.min(desc.Height);
        let left = (desc.Width - side) / 2;
        let top = (desc.Height - side) / 2;
        let crop = D3D11_BOX {
            left,
            top,
            front: 0,
            right: left + side,
            bottom: top + side,
            back: 1,
        };
        let mut staging = None;
        device.CreateTexture2D(
            &D3D11_TEXTURE2D_DESC {
                Width: side,
                Height: side,
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ..desc
            },
            None,
            Some(&mut staging),
        )?;
        Ok(Target {
            size: (w, h),
            surface,
            texture,
            staging: staging.ok_or(E_FAIL)?,
            context: device.GetImmediateContext()?,
            crop,
        })
    }
}

impl Target {
    fn read(&self) -> Result<cpui::Bitmap> {
        let side = self.crop.right - self.crop.left;
        let stride = side as usize * 4;
        let mut pixels = vec![0u8; stride * side as usize];
        // Both textures belong to this context. Only map the square staging texture;
        // RowPitch includes driver padding. No mapped reference escapes Unmap.
        unsafe {
            self.context.CopySubresourceRegion(
                &self.staging,
                0,
                0,
                0,
                0,
                &self.texture,
                0,
                Some(&self.crop),
            );
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            for (y, row) in pixels.chunks_exact_mut(stride).enumerate() {
                let src = map.pData.cast::<u8>().add(y * map.RowPitch as usize);
                rgba_row(std::slice::from_raw_parts(src, stride), row);
            }
            self.context.Unmap(&self.staging, 0);
        }
        #[cfg(test)]
        if std::env::var_os("ROCKET_FLASH_TEST").is_some() && pixels[0] > 200 {
            eprintln!("flash");
        }
        cpui::Bitmap::from_rgba(side, side, pixels).ok_or_else(|| E_FAIL.into())
    }
}

fn rgba_row(src: &[u8], dst: &mut [u8]) {
    for (p, out) in src
        .as_chunks::<4>()
        .0
        .iter()
        .zip(dst.as_chunks_mut::<4>().0)
    {
        *out = [p[2], p[1], p[0], 255];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_remote_https_video() {
        assert!(valid_url("https://example.org/clip.mp4?token=abc"));
        for url in [
            "",
            "file:///C:/clip.mp4",
            "http://example.org/v",
            "data:text/plain,x",
        ] {
            assert!(!valid_url(url));
        }
    }

    #[test]
    #[ignore = "needs a Windows media session and ROCKET_TEST_VIDEO pointing to a local MP4"]
    fn native_playback_smoke() {
        let path = std::env::var_os("ROCKET_TEST_VIDEO").unwrap();
        let uri = reqwest::Url::from_file_path(path).unwrap();
        let stream = Stream::spawn(uri.into(), cpui::Waker::new(|| {}));
        let mut frames = 0;
        let mut first = None;
        struct Picture(cpui::Bitmap);
        impl cpui::App for Picture {
            fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
                ui.image(&self.0).size(96, 96);
            }
        }
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        let mut target = cpui::Offscreen::new(96., 96., 1.).unwrap();
        while frames < 100 {
            let bitmap = stream
                .frames
                .recv_timeout(Duration::from_secs(10))
                .expect("no decoded frame");
            ctx.frame(&mut target, &mut Picture(bitmap));
            let pixels = &target.snapshot().pixels;
            frames += 1;
            if first.get_or_insert_with(|| pixels.clone()) != pixels {
                break;
            }
        }
        assert!(frames < 100, "only a static frame");
        stream.controls.send(Control::Pause(true)).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let _ = stream.frames.try_recv();
        assert!(matches!(
            stream.frames.recv_timeout(Duration::from_millis(200)),
            Err(channel::RecvTimeoutError::Timeout)
        ));
        stream.controls.send(Control::Pause(false)).unwrap();
        assert!(stream.frames.recv_timeout(Duration::from_secs(3)).is_ok());
        drop(stream.controls);
        assert!(matches!(
            stream.frames.recv_timeout(Duration::from_secs(3)),
            Err(channel::RecvTimeoutError::Disconnected)
        ));
    }

    #[test]
    #[ignore = "set ROCKET_TEST_VIDEO to a moving local MP4"]
    fn playback_benchmark() {
        struct Picture(cpui::Bitmap);
        impl cpui::App for Picture {
            fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
                ui.image(&self.0).size(348, 348);
            }
        }
        for render in [false, true] {
            let path = std::env::var_os("ROCKET_TEST_VIDEO").unwrap();
            let uri = reqwest::Url::from_file_path(path).unwrap();
            let mut ctx = cpui::Context::new(cpui::Theme::dark());
            let mut target = cpui::Offscreen::new(348., 348., 1.).unwrap();
            let stream = Stream::spawn(uri.into(), cpui::Waker::new(|| {}));
            let mut intervals = Vec::new();
            let mut prev = Instant::now();
            let mut start = prev;
            for i in 0..=240 {
                let frame = stream.frames.recv_timeout(Duration::from_secs(10)).unwrap();
                if render {
                    ctx.frame(&mut target, &mut Picture(frame));
                }
                let now = Instant::now();
                if i <= 4 {
                    start = now;
                } else {
                    intervals.push((now - prev).as_secs_f64() * 1000.);
                }
                prev = now;
                if (now - start).as_secs() >= 5 {
                    break;
                }
            }
            intervals.sort_by(f64::total_cmp);
            let n = intervals.len();
            eprintln!(
                "render={render} frames={n} fps={:.2} median={:.2}ms p95={:.2}ms gaps>50ms={}",
                n as f64 / (prev - start).as_secs_f64(),
                intervals[n / 2],
                intervals[n * 95 / 100],
                intervals.iter().filter(|&&t| t > 50.).count()
            );
        }
    }

    #[test]
    fn slow_consumer_gets_latest_frame() {
        let (tx, rx) = crossbeam_channel::bounded(1);
        for side in 1..=3 {
            publish(
                &tx,
                &rx,
                cpui::Bitmap::from_rgba(side, 1, vec![0; side as usize * 4]).unwrap(),
            );
        }
        assert_eq!(rx.try_recv().unwrap().size(), (3, 1));
        assert!(rx.is_empty());
    }

    #[test]
    fn readback_swaps_channels_and_forces_alpha() {
        let mut out = [0; 12];
        rgba_row(&[1, 2, 3, 0, 4, 5, 6, 7, 8, 9, 10, 11], &mut out);
        assert_eq!(out, [3, 2, 1, 255, 6, 5, 4, 255, 10, 9, 8, 255]);
    }

    #[test]
    #[ignore = "set ROCKET_TEST_VIDEO to a short local MP4"]
    fn loop_benchmark() {
        struct Card(cpui::Bitmap);
        impl cpui::App for Card {
            fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
                ui.column()
                    .size(348, 348)
                    .rounded(crate::style::R_CARD)
                    .overflow_hidden()
                    .border(1, crate::style::OUTLINE)
                    .children(|ui| {
                        ui.image(&self.0).size(348, 348);
                    });
            }
        }
        let path = std::env::var_os("ROCKET_TEST_VIDEO").unwrap();
        let uri = reqwest::Url::from_file_path(path).unwrap();
        let mut ctx = cpui::Context::new(crate::style::theme());
        let mut dst = cpui::Offscreen::new(crate::ui::W, crate::ui::H, 1.).unwrap();
        let stream = Stream::spawn(uri.into(), cpui::Waker::new(|| {}));
        let mut gaps = Vec::new();
        let mut prev = None;
        let mut start = None;
        loop {
            let frame = stream.frames.recv_timeout(Duration::from_secs(10)).unwrap();
            ctx.frame(&mut dst, &mut Card(frame));
            let now = Instant::now();
            if let Some(p) = prev {
                gaps.push(now.duration_since(p).as_secs_f64() * 1000.);
            }
            prev = Some(now);
            if start.get_or_insert(now).elapsed() >= Duration::from_secs(10) {
                break;
            }
        }
        let n = gaps.len();
        gaps.sort_by(f64::total_cmp);
        eprintln!(
            "frames={} fps={:.2} p95={:.2}ms gaps>100ms={:?}",
            n + 1,
            n as f64 * 1000. / gaps.iter().sum::<f64>(),
            gaps[n * 95 / 100],
            gaps.iter()
                .filter(|&&g| g > 100.)
                .map(|&g| g as u64)
                .collect::<Vec<_>>()
        );
    }
}
