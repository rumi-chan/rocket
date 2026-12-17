//! AppKit menu items must be created on the main thread after the event loop starts.
use crate::ui::{RocketApp, W};
use cpui::{App, AppControl, Frame, Rect, Ui};
use objc2::MainThreadMarker;
use objc2_app_kit::NSScreen;

#[derive(Default)]
pub struct Launcher(Option<RocketApp>);

impl App for Launcher {
    fn update(&mut self, app: &mut AppControl<'_>) {
        self.0.get_or_insert_with(crate::build_app).update(app);
    }

    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.0.get_or_insert_with(crate::build_app).ui(ui);
    }

    fn paint(&mut self, tag: u32, frame: &mut Frame<'_>, rect: Rect) {
        if let Some(app) = &mut self.0 {
            app.paint(tag, frame, rect);
        }
    }
}

// tray-icon reports physical pixels from the top left. cpui uses logical points.
pub fn popup(rect: tray_icon::Rect) -> (f32, f32) {
    let mtm = MainThreadMarker::new().expect("menu bar events run on main thread");
    let Some(screen) = NSScreen::mainScreen(mtm) else {
        return (12., 48.);
    };
    let bounds = screen.visibleFrame();
    let scale = screen.backingScaleFactor();
    let left = bounds.origin.x + 6.;
    let right = (bounds.origin.x + bounds.size.width - W as f64 - 6.).max(left);
    let center = (rect.position.x + rect.size.width as f64 / 2.) / scale;
    let bottom = (rect.position.y + rect.size.height as f64) / scale;
    (
        (center - W as f64 / 2.).clamp(left, right) as f32,
        bottom as f32 + 6.,
    )
}
