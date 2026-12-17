use super::*;
use crate::video::{Control, Stream};
use crossbeam_channel::TryRecvError;

const SETTLE: Duration = Duration::from_millis(220);

#[derive(Default)]
pub(super) struct Playback {
    clip: Option<Clip>,
    shown: bool,
}

struct Clip {
    id: String,
    url: String,
    start_at: Instant,
    stream: Option<Stream>,
    frame: Option<cpui::Bitmap>,
    failed: bool,
    paused: bool,
    muted: bool,
}

impl Playback {
    pub(super) fn end_frame(&mut self) {
        if !std::mem::take(&mut self.shown) {
            self.clip = None;
        }
    }

    pub(super) fn frame(&mut self, ui: &mut Ui<'_>, id: &str, url: &str) -> Option<cpui::Bitmap> {
        self.shown = true;
        if !self
            .clip
            .as_ref()
            .is_some_and(|c| c.id == id && c.url == url)
        {
            self.clip = Some(Clip {
                id: id.into(),
                url: url.into(),
                start_at: Instant::now() + SETTLE,
                stream: None,
                frame: None,
                failed: false,
                paused: false,
                muted: true,
            });
        }
        let clip = self.clip.as_mut()?;
        if !clip.failed && clip.stream.is_none() {
            // Avoid opening a network stream for every item crossed with the wheel.
            let wait = clip.start_at.saturating_duration_since(Instant::now());
            if !wait.is_zero() {
                ui.request_repaint_after(wait);
                return None;
            }
            clip.stream = Stream::open(url, ui.waker());
            clip.failed = clip.stream.is_none();
        }
        if let Some(stream) = &clip.stream {
            match stream.frames.try_recv() {
                Ok(bitmap) => clip.frame = Some(bitmap),
                Err(TryRecvError::Disconnected) => {
                    clip.failed = true;
                    clip.stream = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        clip.frame.clone()
    }

    pub(super) fn controls(&mut self, ui: &mut Ui<'_>) {
        let Some(clip) = &mut self.clip else { return };
        ui.row()
            .absolute()
            .top(12)
            .right(12)
            .p(3)
            .items_center()
            .rounded_full()
            .bg(style::SCRIM)
            .children(|ui| {
                if clip.failed {
                    let (_, retry) = ui
                        .row()
                        .h(32)
                        .px(10)
                        .center()
                        .gap(5)
                        .children_with_response(|ui| {
                            ui.icon(IconName::Play).size(14);
                            ui.text(tr!("Retry video")).text_size(12);
                        });
                    if retry.clicked() {
                        clip.failed = false;
                        clip.paused = false;
                        clip.muted = true;
                        clip.frame = None;
                        ui.request_repaint();
                    }
                } else if let Some(stream) = &clip.stream
                    && clip.frame.is_some()
                {
                    let (icon, label) = if clip.paused {
                        (IconName::Play, tr!("Resume"))
                    } else {
                        (IconName::Pause, tr!("Pause"))
                    };
                    if button(ui, icon, label) {
                        clip.paused = !clip.paused;
                        let _ = stream.controls.send(Control::Pause(clip.paused));
                        ui.request_repaint();
                    }
                    let (icon, label) = if clip.muted {
                        (IconName::VolumeOff, tr!("Unmute"))
                    } else {
                        (IconName::VolumeHigh, tr!("Mute"))
                    };
                    if button(ui, icon, label) {
                        clip.muted = !clip.muted;
                        let _ = stream.controls.send(Control::Mute(clip.muted));
                        ui.request_repaint();
                    }
                } else {
                    ui.row().px(9).h(26).gap(6).items_center().children(|ui| {
                        ui.icon(IconName::Video).size(14);
                        ui.text(tr!("Loading…")).text_size(12);
                    });
                }
            });
    }
}

fn button(ui: &mut Ui<'_>, icon: IconName, label: &str) -> bool {
    let r = round_press(ui, 32., false, |ui| {
        ui.icon(icon).size(17).aria_label(label);
    });
    ui.tooltip(&r, label);
    r.clicked()
}

#[test]
fn controls_apply_only_to_the_visible_clip() {
    struct Card(Playback, bool);
    impl App for Card {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            if self.1 {
                let frame = self.0.frame(ui, "moment", "https://example.org/v.mp4");
                photo_card(ui).children_with_response(|ui| {
                    if let Some(b) = frame {
                        ui.image(&b).size(PHOTO, PHOTO);
                    }
                    self.0.controls(ui);
                });
            }
            self.0.end_frame();
        }
    }
    let mut app = Card(Playback::default(), true);
    let mut ctx = cpui::Context::new(style::theme());
    let mut target = cpui::Offscreen::new(PHOTO, PHOTO, 1.).unwrap();
    ctx.frame(&mut target, &mut app);
    let (controls, rx) = crossbeam_channel::unbounded();
    let (tx, frames) = crossbeam_channel::bounded(1);
    let clip = app.0.clip.as_mut().unwrap();
    assert!(clip.stream.is_none() && clip.muted);
    clip.stream = Some(Stream {
        controls,
        frames,
        _cancel: tokio::sync::oneshot::channel().0,
    });
    tx.send(cpui::Bitmap::from_rgba(1, 1, vec![12, 42, 84, 255]).unwrap())
        .unwrap();
    ctx.frame(&mut target, &mut app);
    ctx.frame(&mut target, &mut app);
    let mut click = |label: &str| {
        let bounds = ctx
            .accessibility()
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some(label))
            .unwrap()
            .1
            .bounds()
            .unwrap();
        ctx.input.pointer = Some((
            ((bounds.x0 + bounds.x1) / 2.) as f32,
            ((bounds.y0 + bounds.y1) / 2.) as f32,
        ));
        (ctx.input.pressed, ctx.input.down) = (true, true);
        ctx.frame(&mut target, &mut app);
        (ctx.input.released, ctx.input.down) = (true, false);
        ctx.frame(&mut target, &mut app);
        ctx.frame(&mut target, &mut app);
        rx.try_recv().unwrap()
    };
    assert!(matches!(click(tr!("Pause")), Control::Pause(true)));
    assert!(matches!(click(tr!("Resume")), Control::Pause(false)));
    assert!(matches!(click(tr!("Unmute")), Control::Mute(false)));
    assert!(matches!(click(tr!("Mute")), Control::Mute(true)));
    app.1 = false;
    ctx.frame(&mut target, &mut app);
    assert!(app.0.clip.is_none());
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Disconnected)));
}
