//! Read-only desktop view. Never reuse the popup's navigation or seen state.
mod host;
#[cfg(test)]
mod tests;
use super::*;
use crate::activity::RequestKey;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const BAR: f32 = 28.;
const SIZES: [u16; 3] = [220, 284, 356];
pub(super) fn window() -> Window {
    Window::named("rocket.desktop")
}

#[derive(Serialize, Deserialize, Clone, Default, PartialEq)]
#[serde(default)]
struct Preferences {
    enabled: bool,
    author: Option<String>,
    position: Option<(i32, i32)>,
    side: u16,
}
impl Preferences {
    fn side(&self) -> f32 {
        if SIZES.contains(&self.side) {
            self.side as f32
        } else {
            SIZES[1] as f32
        }
    }
}

#[derive(Default)]
pub(super) struct Widget {
    prefs: Preferences,
    path: Option<PathBuf>,
    host: Option<host::Host>,
    last_size: Option<(f32, f32)>,
    settings: bool,
    request: Option<RequestKey>,
    extra: Vec<Moment>,
    failed: bool,
    pub(super) keys: Vec<Key>,
}

impl Widget {
    pub(super) fn enabled(&self) -> bool {
        self.prefs.enabled
    }

    fn save(&self) {
        if let Some(path) = &self.path
            && let Ok(bytes) = serde_json::to_vec(&self.prefs)
            && std::fs::write(path, bytes).is_err()
        {
            crate::log::line("widget: cannot save preferences");
        }
    }

    fn clear(&mut self) {
        if let Some(k) = self.request.take() {
            k.cancel();
        }
        self.extra.clear();
        self.keys.clear();
        self.failed = false;
    }

    pub(super) fn history(&mut self, k: RequestKey, items: Option<Vec<Moment>>) {
        if self
            .request
            .as_ref()
            .is_some_and(|active| active.accepts(&k))
        {
            self.request = None;
            self.failed = items.is_none();
            self.extra = items.unwrap_or_default();
        }
    }
}

fn latest<'a>(
    items: impl Iterator<Item = &'a Moment>,
    author: Option<&str>,
    deleted: &HashSet<String>,
) -> Option<&'a Moment> {
    items
        .filter(|m| !deleted.contains(&m.uid) && author.is_none_or(|a| a == m.user))
        .max_by_key(|m| m.date_ms)
}

impl RocketApp {
    pub(super) fn load_widget(&mut self) {
        let key: String = self.me().bytes().map(|b| format!("{b:02x}")).collect();
        let path = crate::config::data_dir().join(format!("widget-{key}.json"));
        let prefs = std::fs::read(&path)
            .ok()
            .and_then(|v| serde_json::from_slice(&v).ok())
            .unwrap_or_default();
        self.widget = Widget {
            prefs,
            path: Some(path),
            ..Default::default()
        };
        self.fetch_widget_history();
    }

    fn fetch_widget_history(&mut self) {
        self.widget.clear();
        if self.widget.enabled()
            && let Some(author) = self.widget.prefs.author.clone()
            && let Some(session) = self.photo_menu.session.clone()
        {
            let key = RequestKey::new(session, None);
            self.widget.request = Some(key.clone());
            self.send(Cmd::WidgetHistory(key, author));
        }
    }

    pub(super) fn enable_widget(&mut self, enabled: bool) {
        self.widget.prefs.enabled = enabled && self.me.is_some();
        self.widget.settings = false;
        self.widget.save();
        self.fetch_widget_history();
    }

    pub(super) fn update_widget(&mut self, app: &mut AppControl<'_>) {
        let enabled = self.widget.enabled() && self.me.is_some();
        self.menu.widget.set_enabled(self.me.is_some());
        self.menu.widget.set_checked(enabled);
        let open = app.windows().contains(&window());
        if !enabled {
            self.widget.host = None;
            if open {
                app.close_window(window());
            }
        } else if !open {
            self.widget.host = None;
            let side = self.widget.prefs.side();
            app.open_window(
                window(),
                cpui::Options::new(host::title())
                    .icon(crate::icon::logo())
                    .size(side, side + BAR)
                    .decorations(false)
                    .resizable(false)
                    .transparent(true)
                    .focused(false)
                    .skip_taskbar(true)
                    .theme(style::theme()),
            );
        }
    }

    pub(super) fn desktop_ui(&mut self, ui: &mut Ui<'_>) {
        if !self.widget.enabled() || self.me.is_none() {
            return;
        }
        if self.widget.host.as_ref().is_some_and(|h| !h.attached()) {
            self.widget.host = None;
            ui.close_window();
            return;
        }
        if self.widget.host.is_none() {
            match host::Host::attach(self.widget.prefs.position) {
                Ok(h) => self.widget.host = Some(h),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    ui.request_repaint_after(Duration::from_millis(40));
                    return;
                }
                Err(e) => {
                    crate::log::line(&format!("widget: attach failed {e}"));
                    self.error = Some(tr!("Could not attach widget to desktop").into());
                    self.enable_widget(false);
                    ui.close_window();
                    if let Some(rect) = self.tray.rect() {
                        self.show_at(rect, PopupOrigin::Widget);
                    }
                    ui.waker().wake();
                    return;
                }
            }
        }
        let size = ui.window_size();
        if self
            .widget
            .last_size
            .replace(size)
            .is_some_and(|previous| previous != size)
            && let Some(host) = &self.widget.host
            && let Some(pos) = host.position()
        {
            let _ = host.place(pos);
        }
        self.widget.keys.clear();
        if self.widget.settings {
            self.widget_settings(ui);
        } else {
            let moment = latest(
                self.moments.iter().chain(&self.widget.extra),
                self.widget.prefs.author.as_deref(),
                &self.deleted,
            )
            .cloned();
            let author = moment.as_ref().map(|m| m.user.as_str()).or(self
                .widget
                .prefs
                .author
                .as_deref());
            let name = author.map_or_else(
                || "Rocket".to_owned(),
                |id| {
                    if id == self.me() {
                        tr!("You").to_owned()
                    } else {
                        self.name_of(id)
                    }
                },
            );
            let avatar = author
                .and_then(|a| self.users.get(a))
                .and_then(|u| u.profile_picture_url.clone());
            let avatar = avatar.and_then(|url| self.widget_bitmap(url, AVATAR_SIDE));
            let photo = moment
                .as_ref()
                .and_then(|m| self.widget_bitmap(m.thumbnail_url.clone(), SIDE));
            let empty = if self.widget.failed {
                tr!("Retry")
            } else if self.widget.request.is_some() || (moment.is_some() && photo.is_none()) {
                tr!("Loading photo…")
            } else {
                tr!("No photos yet")
            };
            let action = card(
                ui,
                &name,
                avatar.as_ref(),
                moment.as_ref(),
                photo.as_ref(),
                empty,
                self.visible_list().unread(self.me(), &self.seen),
            );
            if action.settings {
                self.widget.settings = true;
                ui.request_repaint();
            }
            if action.open {
                if moment.is_none() && self.widget.failed {
                    self.fetch_widget_history();
                } else {
                    self.open_widget_photo(moment.as_ref());
                }
                ui.waker().wake();
            }
            if let Some(host) = &mut self.widget.host
                && let Some(pos) = host.drag(action.drag)
            {
                self.widget.prefs.position = Some(pos);
                self.widget.save();
            }
        }
        self.sync_images(ui);
        if let Some(wait) = self.cache.take_repaint() {
            ui.request_repaint_after(wait);
        }
        ui.request_repaint_after(Duration::from_secs(30));
    }

    fn widget_bitmap(&mut self, url: String, side: u32) -> Option<cpui::Bitmap> {
        let key = (url, side);
        self.widget.keys.push(key.clone());
        self.cache.get(&key)
    }

    fn open_widget_photo(&mut self, moment: Option<&Moment>) {
        // Keep an in-progress post or profile edit intact.
        if !self.composer.open && !self.profile.editing {
            self.settings = false;
            self.profile.open = false;
            if self.chat {
                self.set_chat(false);
            }
            self.grid = false;
            let index =
                moment.and_then(|m| self.visible_list().iter().position(|p| p.uid == m.uid));
            self.set_filter(if index.is_none() {
                self.widget.prefs.author.clone()
            } else {
                None
            });
            self.index = index.unwrap_or(0);
        }
        if let Some(rect) = self.tray.rect() {
            self.show_at(rect, PopupOrigin::Widget);
        } else {
            self.show = true;
            self.visible = true;
            self.was_focused = false;
            self.opened(PopupOrigin::Widget);
        }
    }

    fn widget_settings(&mut self, ui: &mut Ui<'_>) {
        let mut pick = None;
        let mut hide = false;
        let mut back = false;
        let mut size = None;
        let me = self.me().to_owned();
        ui.column()
            .fill()
            .p(12)
            .gap(8)
            .rounded(24)
            .bg(style::SURFACE)
            .border(1, style::OUTLINE)
            .children(|ui| {
                ui.row().w_fill().items_center().gap(6).children(|ui| {
                    back = round_press(ui, 28., false, |ui| {
                        ui.icon(IconName::ArrowLeft)
                            .size(16)
                            .aria_label(tr!("Back"));
                    })
                    .clicked();
                    ui.text("Widget").font_semibold().text_size(15);
                    ui.spacer();
                    hide = ui.button(tr!("Hide")).small().ghost().clicked();
                });
                ui.row().w_fill().gap(5).children(|ui| {
                    for (side, label) in
                        SIZES
                            .into_iter()
                            .zip([tr!("Small"), tr!("Medium"), tr!("Large")])
                    {
                        let b = ui.button(label).small().w_fill();
                        let b = if self.widget.prefs.side() == side as f32 {
                            b
                        } else {
                            b.outline()
                        };
                        if b.clicked() {
                            size = Some(side);
                        }
                    }
                });
                ui.text(tr!("Show photos from")).text_size(12).muted();
                ui.scroll().fill().children(|ui| {
                    if menu_row(ui, self.widget.prefs.author.is_none(), |ui| {
                        ui.icon(IconName::Users).size(16);
                        ui.text(tr!("Everyone")).text_size(13);
                    }) {
                        pick = Some(None);
                    }
                    let order = friend_order(&self.friends, &self.moments, &self.users);
                    for uid in
                        std::iter::once(me.clone()).chain(order.into_iter().filter(|id| id != &me))
                    {
                        let name = if uid == me {
                            tr!("You").to_owned()
                        } else {
                            self.name_of(&uid)
                        };
                        if menu_row(ui, self.widget.prefs.author.as_ref() == Some(&uid), |ui| {
                            ui.avatar(&name).size(22);
                            ui.text(&name).text_size(13).truncate();
                        }) {
                            pick = Some(Some(uid));
                        }
                    }
                });
            });
        if let Some(side) = size {
            self.widget.prefs.side = side;
            self.widget.save();
            ui.set_window_size(side as f32, side as f32 + BAR);
        }
        if let Some(author) = pick {
            self.widget.prefs.author = author;
            self.widget.save();
            self.fetch_widget_history();
            back = true;
        }
        if back {
            self.widget.settings = false;
            ui.request_repaint();
        }
        if hide {
            self.enable_widget(false);
            ui.waker().wake();
        }
    }
}

#[derive(Default)]
struct Action {
    open: bool,
    drag: bool,
    settings: bool,
}

fn card(
    ui: &mut Ui<'_>,
    name: &str,
    avatar: Option<&cpui::Bitmap>,
    moment: Option<&Moment>,
    photo: Option<&cpui::Bitmap>,
    empty: &str,
    unread: u32,
) -> Action {
    let mut action = Action::default();
    let side = ui.window_size().0;
    ui.column().fill().children(|ui| {
        let (_, picture) = ui
            .column()
            .size(side, side)
            .rounded(side * 0.2)
            .overflow_hidden()
            .center()
            .bg(style::CONTAINER)
            .children_with_response(|ui| {
                if let Some(bitmap) = photo {
                    ui.image(bitmap)
                        .size(side, side)
                        .alt(tr!("Open photo in Rocket"));
                } else {
                    ui.text(empty).text_size(13).muted();
                }
                if let Some(m) = moment {
                    let caption = m
                        .caption
                        .as_deref()
                        .map(str::trim)
                        .filter(|c| !c.is_empty())
                        .unwrap_or(name);
                    ui.row()
                        .absolute()
                        .left(16)
                        .right(16)
                        .bottom(14)
                        .gap(6)
                        .items_center()
                        .children(|ui| {
                            ui.row()
                                .size(32, 32)
                                .rounded_full()
                                .bg(cpui::Color::hex(0xffffff))
                                .center()
                                .children(|ui| {
                                    match avatar {
                                        Some(b) => ui.avatar(name).image(b).size(28),
                                        None => ui.avatar(name).size(28),
                                    };
                                });
                            ui.column()
                                .px(11)
                                .py(6)
                                .rounded(16)
                                .bg(style::SCRIM)
                                .children(|ui| {
                                    ui.text(caption)
                                        .text_size(13)
                                        .font_semibold()
                                        .text_color(style::TEXT)
                                        .line_clamp(2);
                                });
                        });
                    if m.video_url.as_ref().is_some_and(|s| !s.is_empty()) {
                        ui.row()
                            .absolute()
                            .top(14)
                            .left(15)
                            .size(26, 26)
                            .rounded_full()
                            .center()
                            .bg(style::SCRIM)
                            .children(|ui| {
                                ui.icon(IconName::Play).size(14);
                            });
                    }
                }
                if unread > 0 {
                    let count = if unread > 99 {
                        "99+".into()
                    } else {
                        unread.to_string()
                    };
                    ui.row()
                        .absolute()
                        .top(13)
                        .right(15)
                        .h(30)
                        .px(10)
                        .rounded(10)
                        .center()
                        .bg(style::GOLD)
                        .children(|ui| {
                            ui.text(&count)
                                .font_semibold()
                                .text_size(15)
                                .text_color(cpui::Color::hex(0x382300));
                        });
                }
            });
        action.open = picture.clicked();
        action.settings = picture.secondary_clicked();
        let (_, handle) = ui
            .row()
            .w_fill()
            .h(BAR)
            .center()
            .children_with_response(|ui| {
                ui.text("Rocket")
                    .text_size(13)
                    .font_semibold()
                    .text_color(cpui::Color::hex(0xffffff));
            });
        action.drag = handle.pressed();
    });
    action
}
