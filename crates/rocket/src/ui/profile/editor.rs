use super::*;
use crate::images::{MAX_DOWNLOAD_BYTES, crop_avatar, decode_source};
use image::DynamicImage;
use locket_api::profile::{Capability, ProfileField, capability, valid_name};
use std::thread::JoinHandle;

pub(super) fn can_save(c: Capability, dirty: bool, pending: bool) -> bool {
    c.allows_save() && dirty && !pending
}
#[derive(Default)]
pub(in crate::ui) struct Editor {
    pub(in crate::ui) picking: bool,
    pub(in crate::ui) first: String,
    pub(in crate::ui) last: String,
    original_first: String,
    original_last: String,
    load: Option<JoinHandle<Option<DynamicImage>>>,
    source: Option<Arc<DynamicImage>>,
    job: Option<JoinHandle<Option<cpui::Bitmap>>>,
    preview: Option<cpui::Bitmap>,
    zoom: f32,
    center: (f32, f32),
    pointer: Option<(f32, f32)>,
    dirty: bool,
    error: bool,
}
impl Editor {
    pub(super) fn from_user(user: Option<&User>) -> Self {
        let mut e = Self::default();
        if let Some(u) = user {
            e.sync_name(u);
        }
        e
    }
    fn sync_name(&mut self, user: &User) {
        // Rebase each untouched field independently when cached data is replaced.
        for (draft, original, fresh) in [
            (&mut self.first, &mut self.original_first, &user.first_name),
            (&mut self.last, &mut self.original_last, &user.last_name),
        ] {
            if original != fresh {
                if draft.trim() == original.trim() {
                    draft.clone_from(fresh);
                }
                original.clone_from(fresh);
            }
        }
    }
    fn choose(&mut self, ui: &mut Ui<'_>) {
        if self.picking
            && let Some(outcome) = ui.file_dialog_outcome("avatar")
        {
            self.picking = false;
            match outcome {
                cpui::FileDialogOutcome::Chosen([path]) => {
                    let path = path.clone();
                    self.error = false;
                    self.load = Some(std::thread::spawn(move || {
                        use std::io::Read;
                        let mut bytes = Vec::new();
                        std::fs::File::open(path)
                            .ok()?
                            .take(MAX_DOWNLOAD_BYTES as u64 + 1)
                            .read_to_end(&mut bytes)
                            .ok()?;
                        decode_source(&bytes)
                    }));
                }
                cpui::FileDialogOutcome::Unavailable => self.error = true,
                _ => {}
            }
        }
        if self.load.as_ref().is_some_and(|j| j.is_finished()) {
            if let Some(img) = self.load.take().unwrap().join().ok().flatten() {
                self.center = (img.width() as f32 / 2., img.height() as f32 / 2.);
                self.zoom = 1.;
                self.source = Some(Arc::new(img));
                self.dirty = true;
                self.preview = None;
                self.job = None;
            } else {
                self.error = true
            }
        }
        if self.job.as_ref().is_some_and(|j| j.is_finished()) {
            self.preview = self.job.take().unwrap().join().ok().flatten();
            self.error = self.preview.is_none()
        }
        if self.source.is_none()
            && ui
                .button(tr!("Preview photo locally"))
                .small()
                .outline()
                .disabled(self.picking || self.load.is_some())
                .clicked()
        {
            self.picking = true;
            ui.show_file_dialog(
                "avatar",
                cpui::FileDialog::open_file().filter(tr!("Photo"), &["png", "jpg", "jpeg", "webp"]),
            );
        }
        if self.error {
            ui.text(tr!("Could not read photo. Choose a file up to 10 MB."))
                .text_size(12)
                .text_color(style::ERROR);
        }
        if let Some(img) = self.source.clone() {
            ui.row().items_center().w_fill().gap(16).children(|ui| {
                let (_, drag) = ui
                    .row()
                    .size(108, 108)
                    .rounded_full()
                    .bg(style::HIGH)
                    .children_with_response(|ui| {
                        if let Some(b) = &self.preview {
                            ui.avatar("").image(b).size(108);
                        }
                    });
                let prev = self.pointer;
                self.pointer = if drag.pressed() { ui.pointer() } else { None };
                ui.column().w_fill().gap(6).children(|ui| {
                    ui.text(tr!("Drag to crop")).muted().text_size(12);
                    self.dirty |= ui.slider(&mut self.zoom, 1.0..=4.0).changed();
                    if ui.button(tr!("Discard photo")).small().outline().clicked() {
                        self.source = None;
                        self.preview = None;
                        self.job = None;
                    }
                });
                let side = ((img.width().min(img.height()) as f32 / self.zoom) as u32).max(1);
                let half = side as f32 / 2.;
                if let (Some((x, y)), Some((a, b))) = (prev, self.pointer) {
                    self.center.0 -= (a - x) * side as f32 / 108.;
                    self.center.1 -= (b - y) * side as f32 / 108.;
                    self.dirty |= a != x || b != y;
                }
                self.center.0 = self.center.0.clamp(half, img.width() as f32 - half);
                self.center.1 = self.center.1.clamp(half, img.height() as f32 - half);
                if self.dirty && self.job.is_none() && self.source.is_some() {
                    self.dirty = false;
                    let square = (
                        (self.center.0 - half) as u32,
                        (self.center.1 - half) as u32,
                        side,
                    );
                    self.job = Some(std::thread::spawn(move || {
                        cpui::Bitmap::from_rgba(340, 340, crop_avatar(&img, square)?.into_raw())
                    }));
                }
            });
        }
        if self.load.is_some() || self.job.is_some() {
            ui.request_repaint_after(Duration::from_millis(20));
        }
    }
}
impl RocketApp {
    pub(super) fn edit_profile(&mut self, ui: &mut Ui<'_>) {
        let user = self.users.get(self.me()).cloned();
        let Some(u) = user.filter(|_| !self.profile.info_failed) else {
            if self.profile.info.is_some() {
                ui.text(tr!("Loading profile…")).muted();
                return;
            }
            if self.profile.info_failed {
                ui.text(
                    self.profile
                        .message
                        .unwrap_or(tr!("Could not load profile")),
                )
                .muted();
            }
            if ui.button(tr!("Reload profile")).clicked() {
                self.fetch_profile()
            }
            return;
        };
        let pending = self.profile.saving.is_some();
        let editor = &mut self.profile.editor;
        if !pending {
            editor.sync_name(&u);
        }
        let cap = capability(ProfileField::Name);
        ui.text(tr!("Full name")).font_medium();
        ui.row().w_fill().gap(8).children(|ui| {
            for (v, label) in [
                (&mut editor.first, tr!("First name")),
                (&mut editor.last, tr!("Last name")),
            ] {
                let input = ui.text_input(v).placeholder(label).small().w_fill();
                if !cap.allows_save() || pending {
                    input.read_only();
                }
            }
        });
        if self.profile.info.is_some() {
            ui.text(tr!("Loading profile…")).muted();
        } else if let Some(msg) = self.profile.message {
            ui.text(msg).text_size(12);
        }
        let dirty =
            editor.first.trim() != u.first_name.trim() || editor.last.trim() != u.last_name.trim();
        let valid = valid_name(&editor.first, &editor.last);
        if !valid && cap.allows_save() {
            ui.text(tr!("Enter your first and last name."))
                .text_size(12)
                .text_color(style::ERROR);
        }
        let save = can_save(cap, dirty && valid, pending || self.profile.info.is_some());
        let submit = ui.row().gap(8).children(|ui| {
            if ui
                .button(tr!("Cancel"))
                .small()
                .outline()
                .disabled(!dirty || pending)
                .clicked()
            {
                editor.first = u.first_name.clone();
                editor.last = u.last_name.clone();
            }
            ui.button(tr!("Save name"))
                .small()
                .loading(pending)
                .disabled(!save)
                .clicked()
                && save
        });
        if let Some(name) = u.username.as_deref().filter(|n| !n.is_empty()) {
            ui.text(format!("@{name}")).truncate();
        }
        ui.text(tr!("Profile photo")).font_medium();
        editor.choose(ui);
        if submit && let Some(session) = self.photo_menu.session.clone() {
            let k = RequestKey::new(session, None);
            let cmd = Cmd::SaveName(k.clone(), editor.first.clone(), editor.last.clone());
            self.profile.saving = Some(k);
            self.profile.message = None;
            self.send(cmd);
        }
    }
}

#[test]
fn profile_refresh_updates_only_untouched_fields() {
    let cached = User {
        uid: "me".into(),
        first_name: "An".into(),
        last_name: "Le".into(),
        username: None,
        profile_picture_url: None,
    };
    let fresh = User {
        first_name: "Binh".into(),
        last_name: "Tran".into(),
        ..cached.clone()
    };
    for (first, last, expected) in [
        ("An", "Le", ("Binh", "Tran")),
        ("Mai", "Le", ("Mai", "Tran")),
        ("An", "Vo", ("Binh", "Vo")),
        ("Mai", "Vo", ("Mai", "Vo")),
    ] {
        let mut editor = Editor::from_user(Some(&cached));
        editor.first = first.into();
        editor.last = last.into();
        editor.sync_name(&fresh);
        assert_eq!((editor.first.as_str(), editor.last.as_str()), expected);
    }
}
