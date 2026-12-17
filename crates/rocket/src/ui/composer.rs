use super::*;
use crate::{
    activity::RequestKey,
    images::{MAX_DOWNLOAD_BYTES, decode_gallery},
};
use image::{DynamicImage, Pixel, Rgba, codecs::jpeg::JpegEncoder, imageops::FilterType};
use locket_api::upload::{Failure, Photo};
use std::thread::JoinHandle;

#[cfg(test)]
mod tests;
mod webcam;

type Square = (u32, u32, u32);
type Encoded = (cpui::Bitmap, Vec<u8>);

#[derive(Default)]
pub(super) struct Composer {
    pub open: bool,
    nav: Option<Nav>,
    list: bool,
    search: String,
    timer: bool,
    deadline: Option<Instant>,
    saving: Option<JoinHandle<bool>>,
    pub picking: bool,
    load: Option<JoinHandle<Option<DynamicImage>>>,
    camera: Option<webcam::Camera>,
    source: Option<Arc<DynamicImage>>,
    gallery: bool,
    center: (f32, f32),
    zoom: f32,
    live_zoom: f32,
    pointer: Option<(f32, f32)>,
    job: Option<JoinHandle<Option<Encoded>>>,
    requested: Option<Square>,
    preview: Option<Encoded>,
    caption: String,
    choosing: bool,
    selected: HashSet<String>,
    pending: Option<RequestKey>,
    error: Option<&'static str>,
}

fn square(img: &DynamicImage, center: &mut (f32, f32), zoom: f32) -> Square {
    let side = ((img.width().min(img.height()) as f32 / zoom) as u32).max(1);
    let half = side as f32 / 2.;
    center.0 = center.0.clamp(half, img.width() as f32 - half);
    center.1 = center.1.clamp(half, img.height() as f32 - half);
    ((center.0 - half) as u32, (center.1 - half) as u32, side)
}

fn encode(img: &DynamicImage, (x, y, s): Square) -> Option<Encoded> {
    let mut crop = img.crop_imm(x, y, s, s);
    // Flatten before filtering so invisible RGB cannot bleed into the preview or JPEG.
    if crop.color().has_alpha() {
        let bg = style::CONTAINER;
        let matte = Rgba([bg.r, bg.g, bg.b, 1.].map(|c| (255. * c).round() as u8));
        let mut pixels = crop.into_rgba8();
        for pixel in pixels.pixels_mut().filter(|p| p[3] != 255) {
            let mut opaque = matte;
            opaque.blend(pixel);
            opaque[3] = 255; // Avoid fractional alpha from floating-point rounding.
            *pixel = opaque;
        }
        crop = DynamicImage::ImageRgba8(pixels);
    }
    if s > 1020 {
        crop = crop.resize_exact(1020, 1020, FilterType::Triangle)
    }
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, 83)
        .encode_image(&crop.to_rgb8())
        .ok()?;
    let side = crop.width();
    Some((
        cpui::Bitmap::from_rgba(side, side, crop.into_rgba8().into_raw())?,
        bytes,
    ))
}

impl Composer {
    fn stop_camera(&mut self) {
        self.camera = None;
        self.deadline = None;
    }
    pub(super) fn leave_camera(&mut self) {
        self.stop_camera();
        if self.source.is_none() && !self.picking && self.load.is_none() {
            *self = Self::default();
        }
    }
    fn set_image(&mut self, img: DynamicImage, gallery: bool) {
        self.center = (img.width() as f32 / 2., img.height() as f32 / 2.);
        self.source = Some(Arc::new(img));
        self.zoom = 1.;
        self.gallery = gallery;
        self.requested = None;
        self.preview = None;
        self.pointer = None;
        self.error = None;
        self.job = None;
    }

    fn poll(&mut self, ui: &mut Ui<'_>, start_camera: impl FnOnce() -> Option<webcam::Camera>) {
        if self.picking
            && let Some(outcome) = ui.file_dialog_outcome("moment")
        {
            self.picking = false;
            match outcome {
                cpui::FileDialogOutcome::Chosen([path]) => {
                    let path = path.clone();
                    self.error = None;
                    self.load = Some(std::thread::spawn(move || {
                        use std::io::Read;
                        let mut bytes = Vec::new();
                        std::fs::File::open(path)
                            .ok()?
                            .take(MAX_DOWNLOAD_BYTES as u64 + 1)
                            .read_to_end(&mut bytes)
                            .ok()?;
                        decode_gallery(&bytes)
                    }));
                }
                cpui::FileDialogOutcome::Unavailable => {
                    self.error = Some(tr!("Could not open file picker."))
                }
                _ => {}
            }
            ui.focus_window();
        }
        if self.load.as_ref().is_some_and(|j| j.is_finished()) {
            match self.load.take().unwrap().join().ok().flatten() {
                Some(img) => self.set_image(img, true),
                None => {
                    self.error = Some(tr!("Could not read photo. Max 10 MB and 4096 px per side."))
                }
            }
        }
        // Enter live preview directly, including after cancelling the picker.
        // An error requires an explicit retry, never a new capture on every frame.
        if self.open
            && !self.list
            && !self.picking
            && self.load.is_none()
            && self.source.is_none()
            && self.camera.is_none()
            && self.error.is_none()
        {
            self.live_zoom = 1.;
            self.camera = start_camera();
        }
        if let Some(cam) = &mut self.camera
            && cam.poll(ui).is_err()
        {
            self.stop_camera();
            self.error = Some(tr!("Could not open webcam. Check camera permissions."));
        }
        if self.job.as_ref().is_some_and(|j| j.is_finished()) {
            self.preview = self.job.take().unwrap().join().ok().flatten();
            if self.preview.is_none() {
                self.error = Some(tr!("Could not process photo."))
            }
        }
        if self.saving.as_ref().is_some_and(|j| j.is_finished()) {
            self.error = Some(if self.saving.take().unwrap().join().unwrap_or(false) {
                if cfg!(windows) {
                    tr!("Saved to Downloads\\Rocket")
                } else {
                    tr!("Saved to Downloads/Rocket")
                }
            } else {
                tr!("Could not save photo.")
            });
        }
        if self.job.is_some() || self.load.is_some() || self.saving.is_some() {
            ui.request_repaint_after(Duration::from_millis(30));
        }
    }
    fn pick(&mut self, ui: &mut Ui<'_>) {
        self.stop_camera();
        self.picking = true;
        self.error = None;
        ui.show_file_dialog(
            "moment",
            cpui::FileDialog::open_file().filter(tr!("Photo"), &["png", "jpg", "jpeg", "webp"]),
        );
    }
    fn camera_ui(&mut self, ui: &mut Ui<'_>, people: &People<'_>) {
        let busy = self.picking || self.load.is_some();
        let live = self.camera.is_some();
        let editing = self.source.is_some() && !live;
        let ready = self
            .camera
            .as_ref()
            .and_then(webcam::Camera::preview)
            .is_some();
        let mut back = false;
        ui.row().w_fill().h(32).items_center().children(|ui| {
            back = icon(ui, IconName::ArrowLeft, tr!("Back"), 32., !busy);
            ui.spacer();
            let (_, friends) = ui
                .row()
                .rounded_full()
                .bg(style::CONTAINER)
                .border(1, style::OUTLINE)
                .px(13)
                .h(30)
                .gap(6)
                .items_center()
                .children_with_response(|ui| {
                    ui.icon(IconName::Users).size(16);
                    ui.text(if people.ids.len() == 1 {
                        tr!("1 friend").into()
                    } else {
                        tr_format!("{} friends", "{} người bạn", people.ids.len())
                    })
                    .text_size(13)
                    .font_semibold();
                });
            if friends.clicked() && !busy {
                self.stop_camera();
                self.search.clear();
                self.list = true;
            }
            ui.spacer();
            let avatar = round_press(ui, 32., false, |ui| {
                if let Some(b) = people.avatars.get(people.me) {
                    ui.avatar(tr!("You")).image(b).size(32);
                } else {
                    ui.avatar(tr!("You")).size(32);
                }
            });
            ui.tooltip(&avatar, "Profile");
            if avatar.clicked() && !busy {
                self.nav = Some(Nav::Profile);
            }
        });
        if back {
            if live {
                self.leave_camera();
            } else {
                *self = Self::default();
            }
            return;
        }
        let (_, drag) = photo_card(ui)
            .bg(style::CONTAINER)
            .center()
            .children_with_response(|ui| {
                if busy {
                    ui.text(tr!("Opening photo…")).muted();
                } else if live {
                    if let Some(b) = self.camera.as_ref().and_then(webcam::Camera::preview) {
                        let size = PHOTO * self.live_zoom;
                        let offset = (PHOTO - size) * 0.5;
                        ui.row()
                            .absolute()
                            .left(offset)
                            .top(offset)
                            .size(size, size)
                            .children(|ui| {
                                ui.image(b).size(size, size).alt("Webcam");
                            });
                        zoom_controls(ui, &mut self.live_zoom);
                    } else {
                        ui.text(tr!("Starting webcam…")).muted();
                    }
                    ui.row()
                        .absolute()
                        .right(12)
                        .top(12)
                        .rounded_full()
                        .bg(style::SCRIM)
                        .children(|ui| {
                            if icon(ui, IconName::Timer, tr!("3-second timer"), 36., true) {
                                self.timer = !self.timer;
                                self.deadline = None;
                            }
                            if self.timer {
                                ui.text("3 s  ").text_size(12).text_color(AMBER);
                            }
                        });
                    if let Some(t) = self.deadline {
                        ui.row()
                            .absolute()
                            .top(144)
                            .left(144)
                            .size(60, 60)
                            .rounded_full()
                            .bg(style::SCRIM)
                            .center()
                            .children(|ui| {
                                ui.text(t.saturating_duration_since(Instant::now()).as_secs() + 1)
                                    .text_size(28)
                                    .font_semibold();
                            });
                    }
                } else if editing {
                    if let Some((b, _)) = &self.preview {
                        ui.image(b).size(PHOTO, PHOTO).alt(tr!("Drag to crop"));
                    } else {
                        ui.text(tr!("Processing photo…")).muted();
                    }
                    zoom_controls(ui, &mut self.zoom);
                } else {
                    ui.text(if cfg!(windows) {
                        tr!("Retry webcam or choose a photo")
                    } else {
                        tr!("Choose a photo to post")
                    })
                    .muted();
                }
                self.notice(ui);
            });
        if editing
            && !busy
            && let Some(img) = self.source.clone()
        {
            let prev = self.pointer;
            self.pointer = if drag.pressed() { ui.pointer() } else { None };
            if let (Some((x, y)), Some((a, b))) = (prev, self.pointer) {
                let scale = img.width().min(img.height()) as f32 / self.zoom / PHOTO;
                self.center.0 -= (a - x) * scale;
                self.center.1 -= (b - y) * scale;
            }
            let area = square(&img, &mut self.center, self.zoom);
            if self.requested != Some(area) && self.job.is_none() {
                self.requested = Some(area);
                self.job = Some(std::thread::spawn(move || encode(&img, area)));
                ui.request_repaint_after(Duration::from_millis(20));
            }
        }
        let mut shutter = false;
        let mut switch = false;
        let mut pick = false;
        ui.row()
            .w_fill()
            .px(20)
            .items_center()
            .h(60)
            .children(|ui| {
                pick = icon(ui, IconName::UploadLine, tr!("Choose a photo"), 44., !busy);
                ui.spacer();
                if editing {
                    shutter = icon(
                        ui,
                        IconName::ArrowRight,
                        tr!("Choose recipients"),
                        60.,
                        !busy && self.preview.is_some() && self.job.is_none(),
                    );
                } else if cfg!(windows) || live {
                    let (_, r) = ui
                        .row()
                        .size(60, 60)
                        .rounded_full()
                        .center()
                        .border(3, AMBER)
                        .hover(|s| s.bg(AMBER))
                        .children_with_response(|ui| {
                            ui.row()
                                .size(46, 46)
                                .rounded_full()
                                .bg(style::TEXT)
                                .children(|_| {});
                        });
                    ui.tooltip(
                        &r,
                        if live {
                            tr!("Take a photo")
                        } else {
                            tr!("Start webcam")
                        },
                    );
                    shutter = r.clicked() && !busy;
                }
                ui.spacer();
                if !cfg!(windows) && !live {
                    ui.row().size(44, 44).children(|_| {});
                } else {
                    switch = icon(
                        ui,
                        if live {
                            IconName::Close
                        } else {
                            IconName::Camera
                        },
                        if live {
                            tr!("Stop webcam")
                        } else {
                            tr!("Start webcam")
                        },
                        44.,
                        !busy,
                    );
                }
            });
        ui.row().w_fill().h(28).items_center().children(|ui| {
            if !editing && icon(ui, IconName::Image, tr!("Photo history"), 28., !busy) {
                self.nav = Some(Nav::History);
            }
            ui.spacer();
            ui.text(if editing {
                tr!("Drag to crop · Click → to continue")
            } else if live {
                tr!("Take a photo")
            } else {
                if cfg!(windows) {
                    tr!("Retry webcam")
                } else {
                    "JPG · PNG · WebP"
                }
            })
            .text_size(12)
            .muted();
            ui.spacer();
            if !editing && icon(ui, IconName::MessageCircle, "Chat", 28., !busy) {
                self.nav = Some(Nav::Chat);
            }
        });
        if pick && !busy {
            self.pick(ui);
        } else if switch && live {
            self.leave_camera();
        } else if switch || shutter && !live && !editing {
            self.error = None;
            self.live_zoom = 1.;
            self.camera = webcam::Camera::start();
        } else if editing && shutter {
            self.choosing = true;
            self.error = None;
            self.pointer = None;
        } else if ready {
            if shutter && self.timer {
                self.deadline = Some(Instant::now() + Duration::from_secs(3));
            }
            if (shutter && !self.timer || self.deadline.is_some_and(|t| Instant::now() >= t))
                && let Some(img) = self.camera.as_mut().and_then(webcam::Camera::capture)
            {
                self.stop_camera();
                self.set_image(img, false);
                self.zoom = self.live_zoom;
            }
        }
    }
    fn notice(&self, ui: &mut Ui<'_>) {
        if let Some(msg) = self.error {
            ui.row()
                .absolute()
                .top(12)
                .left(10)
                .right(10)
                .center()
                .children(|ui| {
                    ui.column()
                        .rounded(14)
                        .px(12)
                        .py(7)
                        .bg(style::SCRIM)
                        .children(|ui| {
                            ui.text(msg).text_size(12).text_align(Align::Center);
                        });
                });
        }
    }
    fn recipients(&mut self, ui: &mut Ui<'_>, p: &People<'_>) {
        ui.row().w_fill().items_center().children(|ui| {
            if icon(ui, IconName::ArrowLeft, tr!("Back"), 32., true) {
                self.list = false;
            }
            ui.spacer();
            ui.text(tr_format!(
                "{} selected",
                "Đã chọn {} người",
                self.selected.len()
            ))
            .font_semibold();
            ui.spacer();
            if icon(ui, IconName::Check, tr!("Done"), 32., true) {
                self.list = false;
            }
        });
        ui.text_input(&mut self.search)
            .placeholder(tr!("Search friends"))
            .icon(IconName::Search)
            .clearable()
            .w_fill();
        let q = self.search.trim().to_lowercase();
        if q.is_empty() && !p.ids.is_empty() {
            let all = self.selected.len() == p.ids.len();
            if menu_row(ui, all, |ui| {
                ui.icon(IconName::Users);
                ui.text(tr!("All friends"));
            }) {
                self.toggle_all(p.ids);
            }
        }
        ui.scroll().w_fill().max_h(330).children(|ui| {
            let mut found = false;
            for id in p.ids {
                let u = &p.users[id];
                let label = format!(
                    "{} {} {}",
                    u.first_name,
                    u.last_name,
                    u.username
                        .as_ref()
                        .map(|n| format!("@{n}"))
                        .unwrap_or_default()
                );
                if !label.to_lowercase().contains(&q) {
                    continue;
                }
                found = true;
                if menu_row(ui, self.selected.contains(id), |ui| {
                    avatar(ui, p, id, 30);
                    ui.text(label.trim()).text_size(13).truncate();
                }) {
                    self.toggle(id);
                }
            }
            if !found {
                ui.text(tr!("No friends found")).muted();
            }
        });
    }
    fn toggle_all(&mut self, ids: &[String]) {
        if self.selected.len() == ids.len() {
            self.selected.clear()
        } else {
            self.selected.extend(ids.iter().cloned())
        }
    }
    fn toggle(&mut self, id: &str) {
        if !self.selected.remove(id) {
            self.selected.insert(id.to_owned());
        }
    }
    fn send_ui(&mut self, ui: &mut Ui<'_>, p: &People<'_>) -> Option<Photo> {
        let pending = self.pending.is_some();
        let (b, bytes) = self.preview.as_ref()?;
        let mut back = false;
        ui.row().w_fill().h(32).items_center().children(|ui| {
            back = icon(ui, IconName::ArrowLeft, tr!("Adjust crop"), 32., !pending);
            ui.spacer();
            ui.text(if pending {
                tr!("Sending…")
            } else {
                tr!("Send to…")
            })
            .text_size(17)
            .font_semibold();
            ui.spacer();
            if icon(
                ui,
                IconName::Download,
                tr!("Save photo"),
                32.,
                self.saving.is_none() && !pending,
            ) && let Some(s) = p.session.cloned()
            {
                let data = bytes.clone();
                self.saving = Some(std::thread::spawn(move || {
                    dirs::download_dir()
                        .is_some_and(|d| s.save_unique(&d.join("Rocket"), "Rocket", &data).is_ok())
                }));
                ui.request_repaint_after(Duration::from_millis(25));
            }
        });
        if back {
            self.choosing = false;
            self.error = None;
            return None;
        }
        ui.column()
            .size(308, 308)
            .rounded(style::R_CARD)
            .overflow_hidden()
            .children(|ui| {
                ui.image(b).size(308, 308).alt(tr!("Photo to send"));
                ui.row()
                    .absolute()
                    .left(16)
                    .right(16)
                    .bottom(16)
                    .rounded_full()
                    .bg(style::SCRIM)
                    .border(1, cpui::Color::hex(0xffffff).alpha(0.16))
                    .px(14)
                    .py(5)
                    .items_center()
                    .children(|ui| {
                        let input = ui
                            .text_input(&mut self.caption)
                            .placeholder(tr!("Add a message"))
                            .unframed()
                            .w_fill();
                        if pending {
                            input.read_only();
                        }
                    });
            });
        let mut submit = false;
        ui.row()
            .w_fill()
            .px(22)
            .items_center()
            .h(58)
            .children(|ui| {
                if icon(ui, IconName::Close, tr!("Remove photo"), 42., !pending) {
                    self.nav = Some(Nav::Reset);
                }
                ui.spacer();
                let count = self.selected.len();
                let label = if count == 0 {
                    tr!("Choose recipients").into()
                } else if count == 1 {
                    tr!("Send to 1 person").into()
                } else {
                    tr_format!("Send to {count} people", "Gửi cho {count} người")
                };
                submit = icon(ui, IconName::Send, &label, 58., !pending);
                ui.spacer();
                ui.row().size(42, 42).children(|ui| {
                    if icon(ui, IconName::Users, tr!("Recipients"), 42., !pending) {
                        self.search.clear();
                        self.list = true;
                    }
                    if count > 0 {
                        ui.row()
                            .absolute()
                            .right(-4)
                            .top(-3)
                            .h(18)
                            .px(5)
                            .center()
                            .rounded_full()
                            .bg(AMBER)
                            .children(|ui| {
                                ui.text(count)
                                    .text_size(11)
                                    .font_semibold()
                                    .text_color(style::ON_PRIMARY);
                            });
                    }
                });
            });
        if self.nav.is_some() {
            return None;
        }
        if submit && !pending {
            if self.selected.is_empty() {
                self.search.clear();
                self.list = true;
                return None;
            }
            return Some(Photo {
                jpeg: bytes.clone(),
                gallery: self.gallery,
                caption: self.caption.clone(),
                recipients: self.selected.iter().cloned().collect(),
            });
        }
        if p.ids.is_empty() {
            ui.text(tr!("No friends yet")).muted();
            return None;
        }
        ui.row().w_fill().center().gap(4).children(|ui| {
            let all = self.selected.len() == p.ids.len();
            let shown = p.ids;
            for i in 0..=shown.len().min(4) {
                let id = i.checked_sub(1).map(|n| &shown[n]);
                let active = id.map_or(all, |id| self.selected.contains(id));
                let name = id.map_or(tr!("All"), |id| p.users[id].first_name.as_str());
                let (_, r) = ui
                    .column()
                    .w(66)
                    .items_center()
                    .gap(4)
                    .rounded(14)
                    .hover(|s| s.bg(style::HOVER))
                    .children_with_response(|ui| {
                        ui.row()
                            .size(46, 46)
                            .rounded_full()
                            .bg(style::HIGH)
                            .border(
                                if active { 2.5 } else { 1. },
                                if active { AMBER } else { style::OUTLINE },
                            )
                            .center()
                            .children(|ui| {
                                if let Some(id) = id {
                                    avatar(ui, p, id, 38)
                                } else {
                                    ui.icon(IconName::Users).size(21);
                                }
                            });
                        ui.text(name)
                            .text_size(12)
                            .text_color(if active { AMBER } else { style::TEXT_MUTED })
                            .truncate();
                    });
                if r.clicked() && !pending {
                    if let Some(id) = id {
                        self.toggle(id)
                    } else {
                        self.toggle_all(p.ids)
                    }
                }
            }
        });
        None
    }
    fn render(
        &mut self,
        ui: &mut Ui<'_>,
        p: &People<'_>,
        start_camera: impl FnOnce() -> Option<webcam::Camera>,
    ) -> Option<Photo> {
        self.poll(ui, start_camera);
        self.selected.retain(|id| p.ids.contains(id));
        ui.column().fill().items_center().gap(8).children(|ui| {
            if self.list {
                self.recipients(ui, p);
            } else if self.choosing {
                let result = self.send_ui(ui, p);
                if self.error.is_some() {
                    ui.row()
                        .absolute()
                        .top(44)
                        .left(18)
                        .right(18)
                        .children(|ui| self.notice(ui));
                }
                return result;
            } else {
                self.camera_ui(ui, p);
            }
            None
        })
    }
}
fn zoom_controls(ui: &mut Ui<'_>, zoom: &mut f32) {
    ui.row()
        .absolute()
        .left(0)
        .right(0)
        .bottom(14)
        .center()
        .children(|ui| {
            ui.row()
                .rounded_full()
                .bg(style::SCRIM)
                .p(4)
                .gap(4)
                .children(|ui| {
                    for v in [1., 1.5, 2., 3., 4.] {
                        let on = *zoom == v;
                        if round_press(ui, 34., on, |ui| {
                            ui.text(format!("{v}×"))
                                .text_size(12)
                                .font_semibold()
                                .text_color(if on { AMBER } else { style::TEXT });
                        })
                        .clicked()
                        {
                            *zoom = v;
                        }
                    }
                });
        });
}
enum Nav {
    Reset,
    History,
    Chat,
    Profile,
}
const AMBER: cpui::Color = cpui::Color::hex(0xfbbf24);
struct People<'a> {
    users: &'a HashMap<String, User>,
    ids: &'a [String],
    me: &'a str,
    avatars: HashMap<String, cpui::Bitmap>,
    session: Option<&'a crate::photo_export::Session>,
}
fn avatar(ui: &mut Ui<'_>, p: &People<'_>, id: &str, size: u32) {
    let a = ui.avatar(&p.users[id].first_name);
    if let Some(b) = p.avatars.get(id) {
        a.image(b).size(size as f32);
    } else {
        a.size(size as f32);
    }
}
fn icon(ui: &mut Ui<'_>, glyph: IconName, label: &str, side: f32, enabled: bool) -> bool {
    let main = side >= 56.;
    let (_, r) = ui
        .row()
        .size(side, side)
        .rounded_full()
        .center()
        .bg(if main { style::HIGHEST } else { style::HIGH })
        .border(
            if main { 2. } else { 1. },
            if main { AMBER } else { style::OUTLINE },
        )
        .opacity(if enabled { 1. } else { 0.4 })
        .hover(|s| {
            s.bg(if main {
                style::TEXT_MUTED
            } else {
                style::HIGHEST
            })
        })
        .children_with_response(|ui| {
            ui.icon(glyph)
                .size(if main { 26 } else { 18 })
                .aria_label(label);
        });
    ui.tooltip(&r, label);
    r.clicked() && enabled
}
impl RocketApp {
    pub(super) fn compose(&mut self, ui: &mut Ui<'_>) {
        self.scroll_locked = true;
        let mut ids = friend_order(&self.friends, &self.moments, &self.users);
        ids.retain(|id| self.users.contains_key(id) && Some(id) != self.me.as_ref());
        let me = self.me().to_owned();
        let mut avatars = HashMap::new();
        for id in std::iter::once(&me).chain(ids.iter().take(if self.composer.list {
            ids.len()
        } else {
            4
        })) {
            if let Some(u) = self.users.get(id)
                && let Some(url) = &u.profile_picture_url
            {
                let key = (url.clone(), AVATAR_SIDE);
                self.on_screen.push(key.clone());
                if let Some(b) = self.cache.get(&key) {
                    avatars.insert(id.clone(), b);
                }
            }
        }
        let p = People {
            users: &self.users,
            ids: &ids,
            me: &me,
            avatars,
            session: self.photo_menu.session.as_ref(),
        };
        let c = &mut self.composer;
        if let Some(photo) = c.render(ui, &p, || {
            self.visible.then(webcam::Camera::start).flatten()
        }) && let Some(s) = p.session.cloned()
        {
            let k = RequestKey::new(s, None);
            c.pending = Some(k.clone());
            c.error = None;
            self.send(Cmd::Post(k, photo));
        } else if let Some(nav) = c.nav.take() {
            *c = Default::default();
            match nav {
                Nav::Reset => c.open = true,
                Nav::Profile => self.open_profile(),
                Nav::History => self.grid = true,
                Nav::Chat => self.set_chat(true),
            }
        }
    }
    pub(super) fn posted(&mut self, k: RequestKey, result: Result<(), Failure>) {
        let c = &mut self.composer;
        if !c.pending.as_ref().is_some_and(|a| a.accepts(&k)) {
            return;
        }
        c.pending = None;
        match result {
            Ok(()) => {
                *c = Default::default();
                self.photo_menu.notice = Some((tr!("Photo posted").into(), Instant::now()));
                self.send(Cmd::ReloadPhotos);
            }
            Err(Failure::Upload) => c.error = Some(tr!("Upload failed. Photo was not posted.")),
            Err(Failure::Rejected) => {
                c.error = Some(tr!("Photo uploaded but the server rejected the post."))
            }
            Err(Failure::Unknown) => {
                c.error = Some(tr!("Post unconfirmed. Check Profile before trying again."))
            }
        }
    }
}
