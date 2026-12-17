use super::*;
/// The square photo frame, clipped to the card radius.
pub(super) fn photo_card<'u, 'a>(ui: &'u mut Ui<'a>) -> Container<'u, 'a> {
    let card = ui.column().size(PHOTO, PHOTO).rounded(style::R_CARD);
    card.overflow_hidden().border(1, style::OUTLINE)
}

/// A round clickable area of `side` px, lit when `on`.
pub(super) fn round_press(
    ui: &mut Ui<'_>,
    side: f32,
    on: bool,
    content: impl FnOnce(&mut Ui<'_>),
) -> cpui::Response {
    let b = ui.row().size(side, side).center().rounded_full();
    let b = if on {
        b.bg(style::HIGHEST)
    } else {
        b.hover(|s| s.bg(style::HIGH))
    };
    b.children_with_response(content).1
}

pub(super) fn emoji_button(ui: &mut Ui<'_>, emoji: &str, on: bool) -> cpui::Response {
    round_press(ui, 32.0, on, |ui| {
        ui.text(emoji).text_size(17);
    })
}

/// ‹ / › beside the sender. True when clicked while enabled.
pub(super) fn nav_button(ui: &mut Ui<'_>, icon: IconName, enabled: bool, label: &str) -> bool {
    let b = ui
        .row()
        .size(36, 36)
        .center()
        .rounded_full()
        .bg(style::HIGH);
    let b = if enabled {
        b.hover(|s| s.bg(style::HIGHEST))
    } else {
        b.opacity(0.4)
    };
    let (_, r) = b.children_with_response(|ui| {
        ui.icon(icon).size(18).aria_label(label);
    });
    enabled && r.clicked()
}

pub(super) fn tab_label(ui: &mut Ui<'_>, label: &str, on: bool) {
    let t = ui.text(label).text_size(13);
    if on {
        t.font_semibold();
    } else {
        t.font_medium().text_color(style::TEXT_MUTED);
    }
}

pub(super) fn divider_v(ui: &mut Ui<'_>) {
    ui.row().size(1, 12).bg(style::OUTLINE).children(|_| {});
}

/// "<name> ▾" (or "<name> ✕"): the clickable filter part of a tab.
pub(super) fn filter_trigger(ui: &mut Ui<'_>, name: &str, icon: IconName) -> cpui::Response {
    let row = ui.row().gap(2).px(4).items_center().rounded_full();
    let (_, r) = row
        .hover(|s| s.bg(style::HIGH))
        .children_with_response(|ui| {
            ui.text(name)
                .text_size(12)
                .text_color(style::TEXT_MUTED)
                .truncate();
            ui.icon(icon).size(14).text_color(style::TEXT_MUTED);
        });
    r
}

/// One row of the friend menu, with a check when chosen. True when clicked.
pub(super) fn menu_row(ui: &mut Ui<'_>, on: bool, content: impl FnOnce(&mut Ui<'_>)) -> bool {
    let row = ui
        .row()
        .w_fill()
        .gap(8)
        .px(12)
        .py(8)
        .items_center()
        .rounded(8);
    let (_, r) = row
        .hover(|s| s.bg(style::HOVER))
        .children_with_response(|ui| {
            ui.row().w_fill().gap(8).items_center().children(content);
            if on {
                ui.icon(IconName::Check).size(16);
            }
        });
    r.clicked()
}

pub(super) fn camera(ui: &mut Ui<'_>) -> bool {
    let (_, r) = ui
        .row()
        .size(BAR_H, BAR_H)
        .center()
        .children_with_response(|ui| {
            ui.canvas(22, 22).pointer_events_none().paint(|p| {
                let c = style::TEXT;
                for (a, b) in [
                    ((2., 7.), (7., 7.)),
                    ((7., 7.), (9., 4.)),
                    ((9., 4.), (13., 4.)),
                    ((13., 4.), (15., 7.)),
                    ((15., 7.), (20., 7.)),
                    ((20., 7.), (20., 18.)),
                    ((20., 18.), (2., 18.)),
                    ((2., 18.), (2., 7.)),
                ] {
                    p.line(a, b, 1.7, c)
                }
                p.circle((11., 12.), 3.4, 1.6, c);
            });
        });
    ui.tooltip(&r, tr!("Take or upload a photo"));
    r.clicked()
}

#[test]
fn camera_clicks_reach_the_whole_button() {
    struct Bar(usize);
    impl App for Bar {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.row().w_fill().h(BAR_H).children(|ui| {
                ui.spacer();
                if camera(ui) {
                    self.0 += 1;
                }
            });
        }
    }
    for scale in [1., 1.5] {
        let mut bar = Bar(0);
        let mut ctx = cpui::Context::new(style::theme());
        let mut surface = cpui::Offscreen::new(W, BAR_H, scale).unwrap();
        ctx.frame(&mut surface, &mut bar);
        let mid = BAR_H / 2.;
        let edge = BAR_H - 2.;
        for (x, y) in [(2., 2.), (mid, mid), (edge, 2.), (2., edge), (edge, edge)] {
            let before = bar.0;
            ctx.input.pointer = Some((W - BAR_H + x, y));
            (ctx.input.pressed, ctx.input.down) = (true, true);
            ctx.frame(&mut surface, &mut bar);
            (ctx.input.released, ctx.input.down) = (true, false);
            ctx.frame(&mut surface, &mut bar);
            assert_eq!(bar.0, before + 1, "click at ({x}, {y}), scale {scale}");
        }
    }
}
