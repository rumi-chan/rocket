use super::*;
use std::collections::VecDeque;
const LIFE: Duration = Duration::from_millis(1685);
struct Flight {
    start: Instant,
    origin: (f32, f32),
    seed: u64,
}
struct Particle {
    x: f32,
    y: f32,
    size: f32,
    opacity: f32,
    angle: f32,
}
impl Flight {
    fn new(start: Instant, origin: (f32, f32), seed: u64) -> Self {
        Self {
            start,
            origin,
            seed,
        }
    }
    fn sample(&self, now: Instant, i: usize) -> Option<Particle> {
        if i >= 7 {
            return None;
        }
        let elapsed = now
            .checked_duration_since(self.start)?
            .checked_sub(Duration::from_micros(72500 * i as u64))?;
        if elapsed >= Duration::from_millis(1250) {
            return None;
        }
        let t = elapsed.as_secs_f32() / 1.25;
        let phase = i as f32 * 2.4 + (self.seed % 31) as f32 * 0.81;
        let wave = (phase + t * 6.).sin();
        let (x, y) = self.origin;
        let reach = 245. + 65. * phase.cos();
        Some(Particle {
            x: (x + ((W * 0.5 - x) * 0.72 + phase.sin() * 93. + wave * 26.) * t)
                .clamp(20., W - 20.),
            y: y - reach * t * (1.35 - 0.35 * t),
            size: (37. + phase.cos() * 8.) * (0.65 + 0.35 * (t * 6.).min(1.)),
            opacity: ((1. - t) * 2.5).min(1.),
            angle: wave * 0.24,
        })
    }
}
// Rasterize once per burst. cpui's text painter has no rotation transform.
struct Glyph(String);
impl App for Glyph {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.row().fill().center().children(|ui| {
            ui.text(&self.0).text_size(42);
        });
    }
}
fn sprites(emoji: &str) -> Vec<Vec<u8>> {
    let mut fonts = cpui::FontSet::default();
    fonts.ui = vec![cpui::FontSpec::Name(
        (if cfg!(target_os = "macos") {
            "Apple Color Emoji"
        } else {
            "Segoe UI Emoji"
        })
        .into(),
    )];
    let Ok(surface) = cpui::Offscreen::with_fonts(64., 64., 1., &fonts) else {
        return vec![];
    };
    let mut surface = surface.transparent(true).with_threads(1);
    cpui::Context::new(cpui::Theme::dark()).frame(&mut surface, &mut Glyph(emoji.to_owned()));
    let pixels = &surface.snapshot().pixels;
    (-4..=4)
        .map(|step| {
            let (s, c) = (step as f32 * 0.06).sin_cos();
            let mut data = vec![0; 64 * 64 * 4];
            for (i, rgba) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let x = (i % 64) as f32 - 31.5;
                let y = (i / 64) as f32 - 31.5;
                let a = (32. + c * x + s * y).floor() as i32;
                let b = (32. + c * y - s * x).floor() as i32;
                if (0..64).contains(&a) && (0..64).contains(&b) {
                    let [alpha, r, g, b] = pixels[(a + 64 * b) as usize].to_be_bytes();
                    if alpha > 0 {
                        let straight = |v: u8| (v as u32 * 255 / alpha as u32).min(255) as u8;
                        rgba.copy_from_slice(&[straight(r), straight(g), straight(b), alpha]);
                    }
                }
            }
            data
        })
        .collect()
}
struct Burst {
    uid: String,
    emoji: String,
    flight: Flight,
    frames: Arc<Vec<Vec<u8>>>,
}
#[derive(Default)]
pub(in crate::ui) struct Flights {
    items: VecDeque<Burst>,
    seed: u64,
}
impl Flights {
    pub(super) fn push(&mut self, uid: &str, emoji: &str, origin: (f32, f32), now: Instant) {
        self.seed = self.seed.wrapping_add(1);
        let frames = self
            .items
            .iter()
            .find(|b| b.emoji == emoji)
            .map(|b| b.frames.clone())
            .unwrap_or_else(|| Arc::new(sprites(emoji)));
        if self.items.len() >= 3 {
            self.items.pop_front();
        }
        self.items.push_back(Burst {
            uid: uid.into(),
            emoji: emoji.into(),
            flight: Flight::new(now, origin, self.seed),
            frames,
        });
    }
    pub(in crate::ui) fn retain(&mut self, uid: Option<&str>, now: Instant) {
        self.items
            .retain(|b| Some(b.uid.as_str()) == uid && now.duration_since(b.flight.start) < LIFE)
    }
    pub(in crate::ui) fn show(&self, ui: &mut Ui<'_>, now: Instant) {
        if self.items.is_empty() {
            return;
        }
        for (j, b) in self.items.iter().enumerate() {
            for i in 0..7 {
                if let Some(p) = b.flight.sample(now, i) {
                    let angle = ((p.angle / 0.06).round() as i32 + 4) as usize;
                    let tag = (j * 9 + angle) as u32;
                    ui.row()
                        .absolute()
                        .left(p.x - p.size / 2.)
                        .top(p.y - p.size / 2.)
                        .opacity(p.opacity)
                        .children(|ui| {
                            if b.frames.is_empty() {
                                ui.canvas(p.size, p.size)
                                    .pointer_events_none()
                                    .paint(|painter| {
                                        painter.text(
                                            cpui::Font::ui(p.size * 0.7),
                                            (0., 0.),
                                            &b.emoji,
                                            style::TEXT,
                                        )
                                    });
                            } else {
                                ui.custom_area(tag, p.size, p.size).pointer_events_none();
                            }
                        });
                }
            }
        }
        ui.request_repaint_after(Duration::from_micros(16667));
    }
    pub(in crate::ui) fn paint(&self, tag: u32, f: &mut cpui::Frame<'_>, rect: cpui::Rect) {
        if let Some(data) = self
            .items
            .get(tag as usize / 9)
            .and_then(|b| b.frames.get(tag as usize % 9))
        {
            f.pixels_scaled(rect, 64, 64, data, rect);
        }
    }
}
#[test]
fn flight_timing() {
    let now = Instant::now();
    let f = Flight::new(now, (300., 450.), 1);
    assert!(f.sample(now, 0).is_some());
    assert!(f.sample(now + Duration::from_millis(434), 6).is_none());
    let t = now + Duration::from_millis(435);
    assert_eq!((0..8).filter(|&i| f.sample(t, i).is_some()).count(), 7);
    assert!(f.sample(now + Duration::from_millis(1685), 6).is_none());
}
#[test]
fn flight_spam() {
    let mut q = Flights::default();
    let now = Instant::now();
    for _ in 0..4 {
        q.push("a", "❤️", (200., 420.), now)
    }
    assert_eq!(q.items.len(), 3);
    q.retain(Some("b"), now);
    assert!(q.items.is_empty());
    q.push("b", "❤️", (200., 420.), now);
    q.retain(None, now);
    assert!(q.items.is_empty());
}

#[test]
fn flight_visible_pixels() {
    let frames = sprites("❤️");
    assert_eq!(frames.len(), 9);
    for f in frames {
        let count = f.as_chunks::<4>().0.iter().filter(|c| c[3] > 0).count();
        assert!((50..3900).contains(&count), "{count}");
    }
}
