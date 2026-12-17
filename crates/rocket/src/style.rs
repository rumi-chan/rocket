//! Design tokens from `design/rocket_design_system.md` (dark, "warm charcoal") and the theme
//! built from them.

use cpui::{Color, Container, Theme, Ui};

/// Behind the window's rounded corners.
pub const BG: Color = Color::hex(0x161514);
/// Window surface.
pub const SURFACE: Color = Color::hex(0x1C1B1A);
/// Cards, pill groups, chat list.
pub const CONTAINER: Color = Color::hex(0x242321);
/// Buttons, inputs, menus.
pub const HIGH: Color = Color::hex(0x2E2D2B);
/// Selected tab.
pub const HIGHEST: Color = Color::hex(0x383633);
pub const TEXT: Color = Color::hex(0xF4F0ED);
pub const TEXT_MUTED: Color = Color::hex(0xA6A29C);
pub const OUTLINE: Color = Color::hex(0x3A3835);
pub const PRIMARY: Color = Color::hex(0xEAE6E1);
pub const GOLD: Color = Color::hex(0xFFD84D);
pub const ON_PRIMARY: Color = Color::hex(0x1C1B1A);
pub const ERROR: Color = Color::hex(0xFFB4AB);
/// Caption pill over a photo (the mockup blurs behind it; cpui cannot).
pub const SCRIM: Color = Color::hex(0x141414).alpha(0.65);
pub const DIVIDER: Color = Color::hex(0xFFFFFF).alpha(0.07);
pub const HOVER: Color = Color::hex(0xFFFFFF).alpha(0.04);

pub const R_WINDOW: f32 = 24.0;
pub const R_CARD: f32 = 26.0;
pub const R_CELL: f32 = 20.0;
pub const R_MENU: f32 = 16.0;
pub const R_BUBBLE: f32 = 18.0;
pub const PAD: f32 = 16.0;
pub const GAP: f32 = 12.0;

pub fn theme() -> Theme {
    let mut t = Theme::dark();
    t.background = SURFACE;
    t.foreground = TEXT;
    t.surface = HIGH;
    t.muted = CONTAINER;
    t.muted_foreground = TEXT_MUTED;
    t.border = OUTLINE;
    t.border_strong = Color::hex(0x797672);
    t.accent = PRIMARY;
    t.accent_hover = TEXT;
    t.accent_active = Color::hex(0xC9C6C3);
    t.accent_foreground = ON_PRIMARY;
    t.secondary = HIGH;
    t.secondary_foreground = TEXT;
    t.danger = ERROR;
    t.danger_foreground = Color::hex(0x690005);
    t.ring = PRIMARY.alpha(0.4);
    t.scrim = BG.alpha(0.6);
    t.tooltip = PRIMARY;
    t.tooltip_foreground = ON_PRIMARY;
    t.font_size = 14.0;
    t.font_size_sm = 12.0;
    t.with_radius(12)
}

/// A tab pill: raised and outlined when selected, bare otherwise.
pub fn tab<'u, 'a>(ui: &'u mut Ui<'a>, selected: bool) -> Container<'u, 'a> {
    let pill = ui.row().gap(2).px(6).h(28).items_center().rounded_full();
    if selected {
        pill.bg(HIGHEST).border(1, OUTLINE)
    } else {
        pill.hover(|s| s.bg(HIGH))
    }
}
