#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(target_os = "macos")]
mod macos;

#[macro_use]
mod i18n;
mod activity;
#[cfg(windows)]
mod autostart;
mod cache;
mod config;
mod icon;
mod images;
mod log;
#[cfg(windows)]
mod notifications;
mod photo_export;
mod recent;
mod secrets;
mod state;
mod style;
mod ui;
mod video;
mod worker;

use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};

use cpui::{FontSpec, Options, Waker};
#[cfg(windows)]
use tray_icon::menu::CheckMenuItem;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{TrayIconBuilder, TrayIconEvent};

use crate::config::{Config, data_dir};
use crate::icon::TrayState;

fn main() -> Result<(), cpui::Error> {
    log::init();
    // Panics on the network thread or in its tasks print to a console nobody sees.
    std::panic::set_hook(Box::new(|p| log::line(&format!("panic: {p}"))));
    #[cfg(windows)]
    let app = build_app();
    #[cfg(target_os = "macos")]
    let app = macos::Launcher::default();
    cpui::run(options(), app)
}

fn build_app() -> ui::RocketApp {
    let cfg = Config::load();
    cfg.language.activate();

    let waker_slot: Arc<Mutex<Option<Waker>>> = Arc::default();
    let wake = {
        let slot = waker_slot.clone();
        move || {
            if let Some(w) = slot.lock().unwrap().as_ref() {
                w.wake();
            }
        }
    };
    let (tray_tx, tray_rx) = channel();
    {
        let wake = wake.clone();
        TrayIconEvent::set_event_handler(Some(move |e| {
            let _ = tray_tx.send(e);
            wake();
        }));
    }

    let (ev_tx, ev_rx) = channel();
    let (cmd, img, setup_hint) = if let Some(worker_cfg) = cfg.for_worker() {
        let (cmd, img) = worker::spawn(worker_cfg, ev_tx, wake.clone());
        (Some(cmd), Some(img), None)
    } else {
        log::line("config.toml lacks api_key or project_id");
        let hint = data_dir().join("config.toml").display().to_string();
        (None, None, Some(hint))
    };

    // Re-point an existing entry at this exe, in case it moved since autostart was turned on.
    #[cfg(windows)]
    if cfg.autostart && !autostart::is_enabled() {
        let _ = autostart::set(true);
    }
    let (menu_tx, menu_rx) = channel();
    MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
        let _ = menu_tx.send(e);
        wake();
    })));
    let menu = ui::TrayMenu {
        open: MenuItem::new(tr!("Open"), true, None),
        #[cfg(windows)]
        widget: CheckMenuItem::new(tr!("Desktop widget"), false, false, None),
        #[cfg(windows)]
        autostart: CheckMenuItem::new(
            tr!("Start with Windows"),
            true,
            autostart::is_enabled(),
            None,
        ),
        logout: MenuItem::new(tr!("Sign out"), true, None),
        quit: MenuItem::new(tr!("Exit"), true, None),
        events: menu_rx,
    };
    let context = Menu::with_items(&[
        &menu.open,
        #[cfg(windows)]
        &menu.widget,
        #[cfg(windows)]
        &menu.autostart,
        &PredefinedMenuItem::separator(),
        &menu.logout,
        &menu.quit,
    ])
    .expect("tray menu");
    let tray = TrayIconBuilder::new()
        .with_icon(ui::tray_icon(0, TrayState::Offline, icon::light_tray()))
        .with_tooltip("Rocket")
        .with_menu(Box::new(context))
        // Left click toggles the popup; the menu is for the right button only.
        .with_menu_on_left_click(false)
        .build()
        .expect("tray icon");

    ui::RocketApp::new(
        tray,
        tray_rx,
        menu,
        ev_rx,
        waker_slot,
        cmd,
        img,
        setup_hint,
        cfg.clone(),
    )
}

fn options() -> Options {
    let options = Options::new("Rocket")
        .icon(icon::logo())
        .size(ui::W, ui::H)
        .decorations(false)
        .resizable(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .visible(false)
        // Rounded corners: the root column paints the window shape.
        .transparent(true)
        .theme(style::theme());
    #[cfg(windows)]
    let options = options
        .font(FontSpec::Name("Segoe UI Variable Text".into()))
        .font(FontSpec::Name("Segoe UI".into()))
        // Reaction buttons are emoji; the UI fonts have none.
        .font(FontSpec::Name("Segoe UI Emoji".into()));
    #[cfg(target_os = "macos")]
    let options = options
        .font(FontSpec::Name("Helvetica Neue".into()))
        .font(FontSpec::Name("Apple Color Emoji".into()));
    options
}
