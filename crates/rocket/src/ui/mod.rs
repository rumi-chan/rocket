//! The tray popup: photo tab and login form. All network work goes through `worker::Cmd`.

mod account;
mod activity;
#[cfg(windows)]
mod alerts;
mod auth;
mod chat;
mod composer;
#[cfg(windows)]
mod desktop;
mod events;
mod feed;
mod filter;
mod grid;
mod photo_menu;
#[cfg(windows)]
mod playback;
mod profile;
mod reactions;
mod settings;
mod widgets;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use widgets::*;

use cpui::{Align, App, AppControl, Container, IconName, Side, Style, Ui, Waker, Window};
use locket_api::{Conversation, Friend, Message, Moment, User};
use tokio::sync::mpsc::UnboundedSender;
#[cfg(windows)]
use tray_icon::menu::CheckMenuItem;
use tray_icon::menu::{MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, Rect, TrayIcon, TrayIconEvent};

#[cfg(windows)]
use crate::autostart;
use crate::cache::BitmapCache;
use crate::config::Config;
use crate::icon::{TrayState, icon_rgba};
use crate::images::{AVATAR_SIDE, ImageRequest, Key, PREFETCH, SIDE};
use crate::state::{MomentOrder, MomentView, Persisted, friend_order, prune_seen};
use crate::style;
use crate::worker::{Cmd, Event};

pub const W: f32 = 380.0;
const PHOTO: f32 = W - 2.0 * style::PAD;
/// Top bar, photo nav row and reply bar heights: the window is cut to fit the photo screen.
const BAR_H: f32 = 34.0;
const NAV_H: f32 = 36.0;
const REPLY_H: f32 = 42.0;
pub const H: f32 = 2.0 * style::PAD + BAR_H + PHOTO + NAV_H + REPLY_H + 3.0 * style::GAP;
/// Wheel travel (logical px) that moves one photo.
const WHEEL_STEP: f32 = 60.0;
/// Decoded bitmaps kept in RAM: a photo is 1.6 MB, a grid cell 0.15 MB, an avatar 0.04 MB.
const CACHE_BYTES: usize = 22 * 1024 * 1024;
/// Photos after the current one fetched to disk ahead of time, without decoding.
const PREFETCH_AHEAD: usize = 12;
/// Grid rows below the last visible one decoded ahead of the scroll.
const GRID_AHEAD_ROWS: usize = 2;
/// A failed image is asked for again after this long.
const RETRY_AFTER: Duration = Duration::from_secs(15);
const GRID_GAP: f32 = 4.0;
const CELL: f32 = (W - 2.0 * style::PAD - 2.0 * GRID_GAP) / 3.0;
/// Decode sizes in pixels: about 2x the logical size, for high-DPI screens.
const GRID_SIDE: u32 = 200;

pub fn tray_icon(unread: u32, state: TrayState, light: bool) -> Icon {
    Icon::from_rgba(icon_rgba(unread, state, light), 32, 32).expect("32x32 icon")
}

/// Localized elapsed time in minutes, hours or days.
pub fn ago(now_ms: i64, t_ms: i64) -> String {
    let m = (now_ms - t_ms).max(0) / 60_000;
    match m {
        0 => tr!("just now").into(),
        1..=59 => tr_format!("{m} min ago", "{m} phút trước"),
        60..=1439 => tr_format!("{} hr ago", "{} giờ trước", m / 60),
        1440..=2879 => tr!("1 day ago").into(),
        _ => tr_format!("{} days ago", "{} ngày trước", m / 1440),
    }
}

/// Compact elapsed time for the chat list.
pub fn ago_short(now_ms: i64, t_ms: i64) -> String {
    let m = (now_ms - t_ms).max(0) / 60_000;
    match m {
        0 => tr!("just now").into(),
        1..=59 => tr_format!("{m}m", "{m}ph"),
        60..=1439 => tr_format!("{}h", "{}g", m / 60),
        _ => tr_format!("{}d", "{}n", m / 1440),
    }
}

/// Photo indices to decode, most urgent first: current, then the next ones (where the user is
/// heading), then the previous ones.
pub fn photo_order(index: usize, len: usize) -> Vec<usize> {
    let i = index as isize;
    [i, i + 1, i - 1, i + 2, i + 3, i + 4, i - 2]
        .into_iter()
        .filter(|&j| (0..len as isize).contains(&j))
        .map(|j| j as usize)
        .collect()
}

/// A filtered list is taken only for the friend still selected: a reply for an earlier filter
/// that lands late is dropped.
pub fn accept_filtered(filter: Option<&str>, author: &str) -> bool {
    filter == Some(author)
}

/// Whether the photo tab asks for the next page on its own: older pages exist, none is on its
/// way, the last request did not fail (then only "Retry" asks again), and we are near the end.
pub fn should_load_more(more: bool, sent: bool, failed: bool, index: usize, len: usize) -> bool {
    more && !sent && !failed && index + 3 >= len
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

#[derive(Default)]
struct LoginForm {
    id: String,
    password: String,
    error: Option<String>,
    busy: bool,
}

/// Right-click menu of the tray icon; ids are matched against its events.
pub struct TrayMenu {
    pub open: MenuItem,
    #[cfg(windows)]
    pub widget: CheckMenuItem,
    #[cfg(windows)]
    pub autostart: CheckMenuItem,
    pub logout: MenuItem,
    pub quit: MenuItem,
    pub events: Receiver<MenuEvent>,
}

#[derive(Clone, Copy)]
enum PopupOrigin {
    Tray,
    Widget,
    EditProfile,
}

impl PopupOrigin {
    fn clears_badge(self, stealth: bool) -> bool {
        stealth && matches!(self, Self::Tray)
    }
}

pub struct RocketApp {
    tray: TrayIcon,
    tray_rx: Receiver<TrayIconEvent>,
    events: Receiver<Event>,
    waker_slot: Arc<Mutex<Option<Waker>>>,
    /// None when neither the local nor the build profile is complete; then `setup_hint` is shown.
    cmd: Option<UnboundedSender<Cmd>>,
    setup_hint: Option<String>,
    cfg: Config,
    menu: TrayMenu,
    #[cfg(windows)]
    widget: desktop::Widget,
    #[cfg(windows)]
    alerts: alerts::Alerts,
    main_want: Vec<Key>,
    /// Settings screen in place of photos / chat.
    settings: bool,

    visible: bool,
    was_focused: bool,
    hidden_at: Option<Instant>,
    move_to: Option<(f32, f32)>,
    show: bool,
    launch_editor: bool,

    me: Option<String>,
    login: Option<LoginForm>,
    error: Option<String>,
    online: bool,
    feed_order: MomentOrder,
    filtered_order: MomentOrder,
    unread_moments: std::cell::OnceCell<u32>,
    moments: Vec<Moment>,
    more: bool,
    load_more_sent: bool,
    deleted: HashSet<String>,
    profile: profile::Profile,
    composer: composer::Composer,
    #[cfg(windows)]
    playback: playback::Playback,
    activity: activity::Activity,
    flights: reactions::Flights,
    users: HashMap<String, User>,
    unread_convs: usize,
    seen: HashSet<String>,
    index: usize,
    photo_menu: photo_menu::PhotoMenu,
    wheel: f32,
    scroll_locked: bool,
    was_locked: bool,
    grid_offset: Option<f32>,
    /// Grid of thumbnails instead of one photo.
    grid: bool,
    /// Wanted-image list for the image service; None when not configured.
    img: Option<UnboundedSender<crate::images::Batch>>,
    cache: BitmapCache,
    /// Avatar URL -> latest successful profile fetch, retained across bitmap eviction.
    avatar_versions: HashMap<String, u64>,
    /// Keys drawn this frame, in draw order: wanted first and never evicted.
    on_screen: Vec<Key>,
    /// Last grid row drawn, to decode a little ahead of the scroll.
    grid_last_row: usize,
    failed: HashMap<Key, Instant>,
    /// Photos known to be in the disk cache.
    prefetched: HashSet<String>,
    last_want: Vec<ImageRequest>,
    /// Reply being typed under the current photo.
    reply: String,
    /// (moment uid, emoji, when) of the last reaction sent, lit for REACTED_FOR.
    reacted: Option<(String, String, Instant)>,
    quick: Vec<String>,
    /// Open tab of the emoji picker.
    emoji_tab: usize,
    /// Chat tab instead of photos.
    chat: bool,
    /// Newest first.
    convs: Vec<Conversation>,
    open_conv: Option<String>,
    /// Messages of `open_conv`, oldest first.
    msgs: Vec<Message>,
    chat_input: String,
    shown_icon: Option<(u32, TrayState, bool)>,
    tray_theme_checked: Option<Instant>,
    /// Friend filter for the photo and grid tabs; `None` is everyone.
    filter: Option<String>,
    friends: Vec<Friend>,
    /// History of the filtered friend (kept apart from `moments`, the feed).
    filtered: Vec<Moment>,
    filtered_more: bool,
    /// The filter changed and its first page has not come yet.
    filtered_loading: bool,
    /// The last request for the filtered friend's history failed.
    filter_failed: bool,
}

impl RocketApp {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        tray: TrayIcon,
        tray_rx: Receiver<TrayIconEvent>,
        menu: TrayMenu,
        events: Receiver<Event>,
        waker_slot: Arc<Mutex<Option<Waker>>>,
        cmd: Option<UnboundedSender<Cmd>>,
        img: Option<UnboundedSender<crate::images::Batch>>,
        setup_hint: Option<String>,
        cfg: Config,
    ) -> Self {
        Self {
            tray,
            tray_rx,
            events,
            waker_slot,
            cmd,
            setup_hint,
            cfg,
            menu,
            #[cfg(windows)]
            widget: Default::default(),
            #[cfg(windows)]
            alerts: Default::default(),
            main_want: Vec::new(),
            settings: false,
            visible: false,
            was_focused: false,
            hidden_at: None,
            move_to: None,
            show: false,
            launch_editor: std::env::args_os().any(|arg| arg == "--edit-profile"),
            me: None,
            login: None,
            error: None,
            online: true,
            feed_order: Default::default(),
            filtered_order: Default::default(),
            unread_moments: Default::default(),
            moments: Vec::new(),
            more: false,
            load_more_sent: false,
            deleted: HashSet::new(),
            profile: Default::default(),
            composer: Default::default(),
            #[cfg(windows)]
            playback: Default::default(),
            activity: Default::default(),
            flights: Default::default(),
            users: HashMap::new(),
            unread_convs: 0,
            seen: Persisted::load().seen,
            index: 0,
            photo_menu: Default::default(),
            wheel: 0.0,
            scroll_locked: false,
            was_locked: false,
            grid_offset: None,
            grid: false,
            img,
            cache: BitmapCache::new(CACHE_BYTES),
            avatar_versions: HashMap::new(),
            on_screen: Vec::new(),
            grid_last_row: 0,
            failed: HashMap::new(),
            prefetched: HashSet::new(),
            last_want: Vec::new(),
            reply: String::new(),
            reacted: None,
            quick: crate::recent::defaults(),
            emoji_tab: 0,
            chat: false,
            convs: Vec::new(),
            open_conv: None,
            msgs: Vec::new(),
            chat_input: String::new(),
            shown_icon: None,
            tray_theme_checked: None,
            filter: None,
            friends: Vec::new(),
            filtered: Vec::new(),
            filtered_more: false,
            filtered_loading: false,
            filter_failed: false,
        }
    }

    fn send(&self, c: Cmd) {
        if matches!(c, Cmd::Logout)
            && let Some(s) = &self.photo_menu.session
        {
            s.cancel();
        }
        if let Some(tx) = &self.cmd {
            let _ = tx.send(c);
        }
    }

    fn me(&self) -> &str {
        self.me.as_deref().unwrap_or("")
    }

    /// The feed: what the unread count and stealth work on, whatever the filter.
    fn visible_list(&self) -> MomentView<'_> {
        self.feed_order.view(&self.moments, &self.deleted)
    }

    /// What the photo and grid tabs show: the filtered friend's history, or the feed.
    fn shown_list(&self) -> MomentView<'_> {
        if self.profile.rendered {
            return self
                .profile
                .order
                .view(&self.profile.pages.items, &self.deleted);
        }
        match self.filter {
            Some(_) => self.filtered_order.view(&self.filtered, &self.deleted),
            None => self.visible_list(),
        }
    }

    /// Older pages exist for the shown list.
    fn shown_more(&self) -> bool {
        if self.profile.rendered {
            return self.profile.pages.next.is_some();
        }
        match self.filter {
            Some(_) => self.filtered_more,
            None => self.more,
        }
    }

    fn name_of(&self, uid: &str) -> String {
        self.users
            .get(uid)
            .map_or("…".to_owned(), |u| u.first_name.clone())
    }

    fn unread(&self) -> u32 {
        *self
            .unread_moments
            .get_or_init(|| self.visible_list().unread(self.me(), &self.seen))
            + self.unread_convs as u32
    }

    #[cfg(windows)]
    fn scale(&self) -> f32 {
        use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
        unsafe { GetDpiForSystem() as f32 / 96.0 }
    }

    fn mark_seen(&mut self, uid: &str) {
        if self.seen.insert(uid.to_owned()) {
            self.unread_moments.take();
            self.send(Cmd::Viewed(uid.to_owned()));
        }
    }

    fn resume_chat(&self) {
        if self
            .profile
            .chat_visible(self.visible, self.chat, self.settings)
        {
            self.send(Cmd::ChatTab(true));
            if let Some(c) = self.open_conv.clone() {
                self.send(Cmd::MarkRead(c.clone()));
                self.send(Cmd::OpenConversation(Some(c)));
            }
        }
    }
    fn opened(&mut self, origin: PopupOrigin) {
        self.send(Cmd::PopupOpen(true));
        self.resume_chat();
        if origin.clears_badge(self.cfg.stealth) {
            // Stealth: opening the popup clears the count without telling anyone.
            let me = self.me().to_owned();
            let uids: Vec<String> = self
                .visible_list()
                .iter()
                .filter(|m| m.user != me)
                .map(|m| m.uid.clone())
                .collect();
            for u in uids {
                self.mark_seen(&u);
            }
        }
    }

    fn hidden(&mut self) {
        #[cfg(windows)]
        {
            self.playback = Default::default();
        }
        self.composer.leave_camera();
        self.photo_menu.dismiss();
        self.activity.leave();
        self.flights = Default::default();
        self.reacted = None;
        self.wheel = 0.;
        self.visible = false;
        self.hidden_at = Some(Instant::now());
        self.send(Cmd::PopupOpen(false));
        // Close the thread listener and its fallback timer until the popup reopens.
        if self.chat {
            self.send(Cmd::ChatTab(false));
            self.send(Cmd::OpenConversation(None));
        }
    }

    /// Opens the popup beside the tray icon.
    fn show_at(&mut self, rect: Rect, origin: PopupOrigin) {
        #[cfg(target_os = "macos")]
        {
            self.move_to = Some(crate::macos::popup(rect));
        }
        #[cfg(windows)]
        {
            // ponytail: assumes 1 monitor scale; use the tray's monitor scale for mixed DPI.
            let scale = self.scale();
            let cx = (rect.position.x + rect.size.width as f64 / 2.0) as f32 / scale;
            let top = rect.position.y as f32 / scale;
            self.move_to = Some((cx - W / 2.0, top - H - 12.0));
        }
        self.show = true;
        self.visible = true;
        self.was_focused = false;
        self.opened(origin);
    }

    /// Avatar bitmap through the shared cache, asked for when missing.
    fn avatar_of(&mut self, u: Option<&User>) -> Option<cpui::Bitmap> {
        let key = (u?.profile_picture_url.clone()?, AVATAR_SIDE);
        self.on_screen.push(key.clone());
        self.cache.get(&key)
    }

    /// Builds the wanted list, most urgent first (what is on screen, then what comes next, then
    /// disk prefetches), sends it when it changed, and trims the RAM cache.
    fn popup_images(&self) -> Vec<Key> {
        let list = self.shown_list();
        let mut want: Vec<Key> = self.on_screen.clone();
        if self.grid {
            let next = (self.grid_last_row + 1) * 3;
            let ahead = list.iter().skip(next).take(GRID_AHEAD_ROWS * 3);
            want.extend(ahead.map(|m| (m.thumbnail_url.clone(), GRID_SIDE)));
        } else {
            let order = photo_order(self.index, list.len());
            want.extend(
                order
                    .into_iter()
                    .map(|i| (list[i].thumbnail_url.clone(), SIDE)),
            );
            let ahead = list.iter().skip(self.index + 1).take(PREFETCH_AHEAD);
            want.extend(ahead.map(|m| (m.thumbnail_url.clone(), PREFETCH)));
        }
        want
    }

    fn sync_images(&mut self, ui: &mut Ui<'_>) {
        // The service replaces its whole queue on each batch. Both windows
        // must keep the other one's visible bitmaps pinned and requested.
        if ui.window() == Window::MAIN {
            self.main_want = self.popup_images();
        }
        #[cfg(windows)]
        let mut want = self.widget.keys.clone();
        #[cfg(target_os = "macos")]
        let mut want = Vec::new();
        let mut pinned: HashSet<Key> = want.iter().cloned().collect();
        if self.visible || ui.window() == Window::MAIN {
            pinned.extend(self.on_screen.iter().cloned());
            want.extend(self.main_want.iter().cloned());
        }
        self.cache.trim(&pinned);
        let now = Instant::now();
        self.failed
            .retain(|_, t| now.duration_since(*t) < RETRY_AFTER);
        let mut uniq = HashSet::new();
        let want: Vec<_> = want
            .into_iter()
            .filter_map(|k| {
                let profile_at = if k.1 == AVATAR_SIDE {
                    self.avatar_versions.get(&k.0).copied().unwrap_or_default()
                } else {
                    0
                };
                let done = if k.1 == PREFETCH {
                    self.prefetched.contains(&k.0)
                } else {
                    self.cache.fresh(&k, profile_at)
                };
                (!done && !self.failed.contains_key(&k) && uniq.insert(k.clone()))
                    .then_some(ImageRequest { key: k, profile_at })
            })
            .collect();
        if want != self.last_want
            && let Some(tx) = &self.img
            && let Some(session) = &self.photo_menu.session
        {
            let _ = tx.send((session.clone(), want.clone()));
            self.last_want = want;
        }
        // Come back when the oldest failure may be retried; nothing else would wake us then.
        if let Some(t) = self.failed.values().min() {
            ui.request_repaint_after(RETRY_AFTER.saturating_sub(t.elapsed()));
        }
    }

    fn update_tray(&mut self) {
        let state = if self.online && self.login.is_none() && self.setup_hint.is_none() {
            TrayState::Normal
        } else {
            TrayState::Offline
        };
        let unread = self.unread();
        let light = match (self.shown_icon, self.tray_theme_checked) {
            (Some((_, _, light)), Some(at)) if at.elapsed() < Duration::from_secs(5) => light,
            _ => {
                self.tray_theme_checked = Some(Instant::now());
                crate::icon::light_tray()
            }
        };
        if self.shown_icon != Some((unread, state, light)) {
            self.shown_icon = Some((unread, state, light));
            let _ = self.tray.set_icon(Some(tray_icon(unread, state, light)));
            let tip = if unread > 0 {
                tr_format!("Rocket · {unread} unread", "Rocket · {unread} mục chưa xem")
            } else {
                "Rocket".into()
            };
            let _ = self.tray.set_tooltip(Some(tip));
        }
    }
}

impl App for RocketApp {
    #[cfg(windows)]
    fn close_requested(&mut self, window: Window) -> bool {
        if window == desktop::window() {
            self.enable_widget(false);
        }
        true
    }
    fn paint(&mut self, tag: u32, f: &mut cpui::Frame<'_>, rect: cpui::Rect) {
        self.flights.paint(tag, f, rect)
    }
    fn ui(&mut self, ui: &mut Ui<'_>) {
        #[cfg(windows)]
        if ui.window() == desktop::window() {
            self.desktop_ui(ui);
            return;
        }
        if let Some((x, y)) = self.move_to.take() {
            ui.set_window_position(x, y);
            ui.focus_window();
        }
        let focused = ui.window_focused();
        if self.visible
            && self.was_focused
            && !focused
            && !self.profile.editor.picking
            && !self.composer.picking
        {
            // Clicked outside: behave like a flyout.
            ui.hide_window();
            self.hidden();
        }
        self.was_focused = focused;
        self.on_screen.clear();
        self.was_locked = std::mem::take(&mut self.scroll_locked);

        let window = ui.column().fill().p(style::PAD).gap(style::GAP);
        let window = window.bg(style::SURFACE).rounded(style::R_WINDOW);
        window.border(1, style::OUTLINE).children(|ui| {
            let signed_in = self.setup_hint.is_none() && self.login.is_none();
            if signed_in && self.composer.open {
                self.compose(ui);
            } else if signed_in && self.profile.open {
                self.profile_ui(ui);
            } else {
                if signed_in {
                    self.top_bar(ui);
                }
                if let Some(hint) = self.setup_hint.as_mut() {
                    let setup = ui.column().w_fill().fill().gap(style::GAP).justify_center();
                    setup.children(|ui| {
                        auth::brand_header(ui);
                        ui.text(tr!("First-time setup"))
                            .text_size(15)
                            .font_semibold();
                        ui.text(tr!(
                            "Enter api_key and project_id in this file, then reopen Rocket:"
                        ));
                        // Read-only input: one line, and the path can be copied.
                        ui.text_input(hint).read_only().mono().small().w_fill();
                    });
                } else if self.login.is_some() {
                    self.login_ui(ui);
                } else if self.settings {
                    self.settings_ui(ui);
                } else if self.chat {
                    self.chat_ui(ui);
                } else if self.grid {
                    self.grid_ui(ui);
                } else {
                    self.photos_ui(ui);
                }
            }
            let now = Instant::now();
            if self.visible
                && signed_in
                && !self.grid
                && !self.chat
                && !self.settings
                && !self.profile.open
                && !self.composer.open
            {
                let id = self.shown_list().get(self.index).map(|m| m.uid.clone());
                self.flights.retain(id.as_deref(), now);
                self.flights.show(ui, now);
            } else {
                self.flights.retain(None, now)
            }
            // Over the content, under the top bar: the window has no spare height for a row.
            let notice = self
                .photo_menu
                .notice
                .as_ref()
                .filter(|(_, at)| at.elapsed() < Duration::from_secs(3));
            if let Some((_, at)) = notice {
                ui.request_repaint_after(Duration::from_secs(3).saturating_sub(at.elapsed()));
            }
            if !self.composer.open
                && let Some(e) = notice.map(|(s, _)| s).or(self.error.as_ref())
            {
                let top = style::PAD + BAR_H + 8.0;
                let toast = ui
                    .row()
                    .absolute()
                    .top(top)
                    .left(style::PAD)
                    .right(style::PAD);
                let toast = toast.px(12).py(6).rounded(style::R_MENU).bg(style::HIGHEST);
                toast.border(1, style::OUTLINE).children(|ui| {
                    ui.text(e)
                        .text_size(12)
                        .text_color(if notice.is_some() {
                            style::TEXT
                        } else {
                            style::ERROR
                        })
                        .truncate();
                });
            }
        });
        self.end_activity_frame(ui);
        #[cfg(windows)]
        self.playback.end_frame();
        if !self
            .profile
            .single_photo(self.grid, self.chat, self.settings)
            || self.login.is_some()
            || self.composer.open
        {
            self.wheel = 0.;
        }
        // Here, not in update(): cpui runs update() only on a wake, while clicks, scrolls and
        // view changes only redraw. The frame just built is what decides what to ask for.
        if !self.profile.rendered {
            self.sync_images(ui);
        }
        self.profile.rendered = false;
        if let Some(wait) = self.cache.take_repaint()
            && self.visible
        {
            ui.request_repaint_after(wait);
        }
    }

    fn update(&mut self, app: &mut AppControl<'_>) {
        // Hand the waker to the background senders once.
        self.waker_slot
            .lock()
            .unwrap()
            .get_or_insert_with(|| app.waker());

        while let Ok(e) = self.events.try_recv() {
            self.on_event(e);
        }
        #[cfg(windows)]
        self.notification_actions();
        while let Ok(e) = self.tray_rx.try_recv() {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                rect,
                ..
            } = e
            {
                // The click that stole focus already hid it: don't reopen.
                let just_hidden = self
                    .hidden_at
                    .is_some_and(|t| t.elapsed() < Duration::from_millis(300));
                if self.visible {
                    app.hide_window(Window::MAIN);
                    self.hidden();
                } else if !just_hidden {
                    self.show_at(rect, PopupOrigin::Tray);
                }
            }
        }
        while let Ok(e) = self.menu.events.try_recv() {
            if e.id == *self.menu.open.id() {
                if !self.visible
                    && let Some(rect) = self.tray.rect()
                {
                    self.show_at(rect, PopupOrigin::Tray);
                }
            }
            #[cfg(windows)]
            if e.id == *self.menu.widget.id() {
                self.enable_widget(self.menu.widget.is_checked());
            } else if e.id == *self.menu.autostart.id() {
                // The item already flipped its own check mark.
                let on = self.menu.autostart.is_checked();
                self.set_autostart(on);
            }
            if e.id == *self.menu.logout.id() {
                self.send(Cmd::Logout);
            } else if e.id == *self.menu.quit.id() {
                app.quit();
                return;
            }
        }
        #[cfg(windows)]
        self.update_widget(app);
        if std::mem::take(&mut self.show) {
            app.show_window(Window::MAIN);
            app.focus_window(Window::MAIN);
        }
        self.update_tray();
        // Default update quits when no window is open; a tray app never does.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_reopen_clears_stealth_badge_only_from_tray() {
        assert!(!PopupOrigin::EditProfile.clears_badge(true));
        assert!(PopupOrigin::Tray.clears_badge(true));
        assert!(!PopupOrigin::Tray.clears_badge(false));
    }

    #[test]
    fn current_photo_first_then_ahead_then_behind() {
        assert_eq!(photo_order(5, 20), [5, 6, 4, 7, 8, 9, 3]);
        assert_eq!(photo_order(0, 3), [0, 1, 2]);
        assert_eq!(photo_order(2, 3), [2, 1, 0]);
        assert!(photo_order(0, 0).is_empty());
    }

    #[test]
    fn auto_load_more_waits_after_a_failure() {
        assert!(should_load_more(true, false, false, 7, 10));
        assert!(!should_load_more(true, false, true, 7, 10)); // failed: wait for "Retry"
        assert!(!should_load_more(true, true, false, 7, 10)); // already asked
        assert!(!should_load_more(false, false, false, 7, 10)); // no older page
        assert!(!should_load_more(true, false, false, 2, 10)); // not near the end
    }

    #[test]
    fn filtered_reply_for_old_author_is_ignored() {
        assert!(accept_filtered(Some("a"), "a"));
        assert!(!accept_filtered(Some("b"), "a"));
        assert!(!accept_filtered(None, "a"));
    }

    #[test]
    fn short_relative_time() {
        let m = 60_000;
        assert_eq!(ago_short(10 * m, 10 * m), tr!("just now"));
        assert_eq!(ago_short(10 * m, 5 * m), "5m");
        assert_eq!(ago_short(200 * m, 0), "3h");
        assert_eq!(ago_short(3000 * m, 0), "2d");
    }

    #[test]
    fn relative_time_buckets() {
        let m = 60_000;
        assert_eq!(ago(10 * m, 10 * m), tr!("just now"));
        assert_eq!(ago(10 * m, 5 * m), "5 min ago");
        assert_eq!(ago(200 * m, 0), "3 hr ago");
        assert_eq!(ago(1440 * m, 0), "1 day ago");
        assert_eq!(ago(3000 * m, 0), "2 days ago");
        assert_eq!(ago(0, 5 * m), tr!("just now")); // clock skew: future dates
    }
}
