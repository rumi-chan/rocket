use super::*;
mod editor;
use crate::activity::{Pages, RequestKey};
use editor::Editor;
#[cfg(test)]
use editor::can_save;
#[derive(Default)]
pub(super) struct Profile {
    pub open: bool,
    pub rendered: bool,
    view: Viewport,
    pub editing: bool,
    pub editor: Editor,
    pub order: MomentOrder,
    pub pages: Pages,
    pub page: Option<RequestKey>,
    pub failed: bool,
    pub info: Option<RequestKey>,
    pub info_failed: bool,
    pub saving: Option<RequestKey>,
    pub message: Option<&'static str>,
}
impl Profile {
    pub(super) fn chat_visible(&self, visible: bool, chat: bool, settings: bool) -> bool {
        visible && chat && !settings && !self.open
    }
    pub(super) fn single_photo(&self, grid: bool, chat: bool, settings: bool) -> bool {
        if self.open {
            !self.view.grid && !self.editing
        } else {
            !grid && !chat && !settings
        }
    }
}
impl RocketApp {
    pub(super) fn fetch_profile(&mut self) {
        if let Some(s) = self.photo_menu.session.clone() {
            let k = RequestKey::new(s, None);
            self.profile.info = Some(k.clone());
            self.send(Cmd::Profile(k))
        }
    }
    pub(super) fn profile_page(&mut self) {
        if self.profile.page.is_some() {
            return;
        }
        if let Some(s) = self.photo_menu.session.clone() {
            let k = RequestKey::new(s, None);
            self.profile.page = Some(k.clone());
            self.profile.failed = false;
            self.send(Cmd::ProfilePage(k, self.profile.pages.next.clone()))
        }
    }
}

#[derive(Default)]
struct Viewport {
    grid: bool,
    index: usize,
    offset: Option<f32>,
    row: usize,
}
impl Viewport {
    fn swap(
        &mut self,
        grid: &mut bool,
        index: &mut usize,
        offset: &mut Option<f32>,
        row: &mut usize,
    ) {
        use std::mem::swap;
        swap(&mut self.grid, grid);
        swap(&mut self.index, index);
        swap(&mut self.offset, offset);
        swap(&mut self.row, row);
    }
}
fn profile_header(ui: &mut Ui<'_>, user: Option<&User>, avatar: Option<&cpui::Bitmap>) -> bool {
    let name = user.map_or(tr!("You").to_owned(), |u| {
        format!("{} {}", u.first_name, u.last_name)
    });
    ui.row().w_fill().gap(10).items_center().children(|ui| {
        match avatar {
            Some(b) => ui.avatar(&name).image(b).size(52),
            None => ui.avatar(&name).size(52),
        };
        ui.column().w_fill().gap(3).children(|ui| {
            ui.text(name.trim())
                .font_semibold()
                .text_size(16)
                .truncate();
            if let Some(n) = user.and_then(|u| u.username.as_ref()) {
                ui.text(format!("@{n}")).muted().text_size(13).truncate();
            }
        });
        ui.button(tr!("Edit")).small().outline().clicked()
    })
}
impl RocketApp {
    pub(super) fn open_profile(&mut self) {
        self.photo_menu.dismiss();
        self.flights = Default::default();
        if self.chat {
            self.send(Cmd::ChatTab(false));
            self.send(Cmd::OpenConversation(None));
        }
        self.wheel = 0.;
        self.profile.open = true;
        self.profile.view = Viewport {
            grid: true,
            ..Default::default()
        };
        self.profile.order.invalidate();
        self.profile.pages = Pages::default();
        self.profile_page();
        if self.profile.info.is_none() {
            self.fetch_profile();
        }
    }
    pub(super) fn start_editing(&mut self) {
        self.profile.editor = Editor::from_user(self.users.get(self.me()));
        self.profile.editing = true;
    }
    fn swap_view(&mut self) {
        self.profile.view.swap(
            &mut self.grid,
            &mut self.index,
            &mut self.grid_offset,
            &mut self.grid_last_row,
        );
    }
    pub(super) fn profile_ui(&mut self, ui: &mut Ui<'_>) {
        self.profile.rendered = true;
        self.swap_view();
        let back = ui
            .row()
            .h(BAR_H)
            .w_fill()
            .items_center()
            .gap(10)
            .children(|ui| {
                let b = round_press(ui, BAR_H, false, |ui| {
                    ui.icon(IconName::ChevronLeft)
                        .size(20)
                        .aria_label(tr!("Back"));
                });
                ui.text(if self.profile.editing {
                    tr!("Edit profile")
                } else {
                    "Profile"
                })
                .font_semibold();
                if self.profile.failed
                    && !self.profile.editing
                    && !self.profile.pages.items.is_empty()
                {
                    ui.spacer();
                    if ui
                        .button(tr!("Retry loading photo"))
                        .small()
                        .outline()
                        .clicked()
                    {
                        self.profile_page()
                    }
                }
                b.clicked()
            });
        if back && self.profile.saving.is_none() {
            self.photo_menu.dismiss();
            if self.profile.editing {
                self.profile.editor = Editor::default();
                self.profile.editing = false
            } else if !self.grid {
                self.grid = true
            } else {
                self.profile.open = false;
                self.resume_chat();
                if let Some(k) = self.profile.page.take() {
                    k.cancel()
                }
            }
            self.wheel = 0.;
            ui.request_repaint();
        }
        if self.profile.editing {
            self.edit_profile(ui);
            self.sync_images(ui);
            self.swap_view();
            return;
        }
        if self.grid {
            let user = self.users.get(self.me()).cloned();
            let avatar = self.avatar_of(user.as_ref());
            if profile_header(ui, user.as_ref(), avatar.as_ref()) {
                self.start_editing();
                ui.request_repaint();
            }
            if let Some(msg) = self.profile.message {
                ui.text(msg).text_size(12).muted();
            }
        }
        if self.profile.failed && self.profile.open && self.shown_list().is_empty() {
            if ui
                .button(tr!("Could not load photo · Retry"))
                .small()
                .clicked()
            {
                self.profile_page()
            }
        } else if self.shown_list().is_empty() {
            if self.profile.open && self.profile.page.is_none() && self.shown_more() {
                self.profile_page()
            }
            ui.text(if self.profile.page.is_some() {
                tr!("Loading photo…")
            } else {
                tr!("No photos")
            })
            .muted();
        } else if self.grid {
            ui.key("profile-grid", |ui| self.grid_ui(ui));
        } else {
            self.photos_ui(ui)
        }
        self.sync_images(ui);
        self.swap_view();
    }
}
#[test]
fn profile_navigation() {
    let mut view = Viewport {
        grid: true,
        ..Default::default()
    };
    let (mut grid, mut index, mut offset, mut row) = (true, 8, Some(123.), 9);
    view.swap(&mut grid, &mut index, &mut offset, &mut row);
    assert_eq!(index, 0);
    grid = false;
    index = 2;
    view.swap(&mut grid, &mut index, &mut offset, &mut row);
    assert_eq!((grid, index, offset, row), (true, 8, Some(123.), 9));
    assert_eq!(view.index, 2);
}
#[test]
fn profile_empty() {
    struct Header;
    impl App for Header {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            profile_header(ui, None, None);
        }
    }
    let mut ctx = cpui::Context::new(cpui::Theme::dark());
    let mut surface = cpui::Offscreen::new(W, H, 1.5).unwrap();
    ctx.frame(&mut surface, &mut Header);
}

#[test]
fn profile_save() {
    use locket_api::profile::Capability::*;
    let name = locket_api::profile::capability(locket_api::profile::ProfileField::Name);
    assert!(can_save(name, true, false));
    assert!(!can_save(name, true, true));
    assert!(!can_save(name, false, false));
    assert!(!can_save(Unverified, true, false));
    assert!(!can_save(Blocked, true, false));
    assert!(!can_save(Verified, true, true));
    assert!(can_save(Verified, true, false));
}

#[test]
fn profile_input_routing() {
    let mut p = Profile {
        open: true,
        ..Default::default()
    };
    assert!(!p.chat_visible(true, true, false));
    assert!(p.single_photo(true, true, false));
    p.view.grid = true;
    assert!(!p.single_photo(false, false, false));
    p.open = false;
    assert!(p.chat_visible(true, true, false));
}
