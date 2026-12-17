mod flight;
use super::*;
use crate::recent::emoji_tabs;
pub(super) use flight::Flights;
const EMOJI_COLS: usize = 8;
/// How long a pressed reaction stays lit.
const REACTED_FOR: Duration = Duration::from_millis(1500);
impl RocketApp {
    /// Reply pill under someone else's photo: input, quick reactions, and a picker for more.
    pub(super) fn react_reply_ui(&mut self, ui: &mut Ui<'_>, m: &Moment) {
        let lit = self
            .reacted
            .as_ref()
            .filter(|(uid, _, at)| *uid == m.uid && at.elapsed() < REACTED_FOR)
            .map(|(_, e, at)| (e.as_str(), REACTED_FOR.saturating_sub(at.elapsed())));
        if let Some((_, left)) = lit {
            ui.request_repaint_after(left);
        }
        let lit = lit.map(|(e, _)| e);
        let mut send = false;
        let mut react = None;
        let mut origin = None;
        let bar = ui
            .row()
            .w_fill()
            .h(REPLY_H)
            .gap(2)
            .pl(14)
            .pr(4)
            .items_center();
        let bar = bar
            .rounded_full()
            .bg(style::CONTAINER)
            .border(1, style::OUTLINE);
        bar.children(|ui| {
            let input = ui
                .text_input(&mut self.reply)
                .placeholder(tr!("Reply..."))
                .unframed()
                .w_fill()
                .response();
            self.scroll_locked |= input.focused();
            send = input.submitted();
            for e in &self.quick {
                let button = emoji_button(ui, e, lit == Some(e));
                if button.clicked() {
                    origin = Some(button.rect());
                    react = Some(e.clone());
                }
            }
            // A reaction from the picker lights the picker button.
            let picked = lit.is_some_and(|l| !self.quick.iter().any(|e| e == l));
            let more = round_press(ui, 32.0, picked, |ui| {
                ui.icon(IconName::Smile)
                    .size(18)
                    .text_color(style::TEXT_MUTED);
            });
            origin.get_or_insert(more.rect());
            let tab = &mut self.emoji_tab;
            ui.popover(&more)
                .side(Side::Top)
                .align(Align::End)
                .children(|ui| {
                    self.scroll_locked = true;
                    let (label, set) = emoji_tabs()[*tab];
                    let set: Vec<&'static str> = set.split_whitespace().collect();
                    ui.column().gap(6).children(|ui| {
                        ui.text(label).text_size(12).font_medium().muted().mx(4);
                        ui.scroll().w_fill().h(200).children(|ui| {
                            ui.column().gap(2).children(|ui| {
                                for row in set.chunks(EMOJI_COLS) {
                                    ui.row().gap(2).children(|ui| {
                                        for &e in row {
                                            if emoji_button(ui, e, false).clicked() {
                                                react = Some(e.to_owned());
                                            }
                                        }
                                    });
                                }
                            });
                        });
                        ui.row().w_fill().h(1).bg(style::OUTLINE).children(|_| {});
                        ui.row().gap(2).children(|ui| {
                            for (i, (_, set)) in emoji_tabs().iter().enumerate() {
                                let face = set.split_whitespace().next().unwrap_or("");
                                if emoji_button(ui, face, i == *tab).clicked() {
                                    *tab = i;
                                }
                            }
                        });
                    });
                    if react.is_some() {
                        ui.close_popover();
                    }
                });
        });
        if let Some(emoji) = react {
            if let Some(r) = origin {
                self.flights.push(
                    &m.uid,
                    &emoji,
                    (r.x + r.w / 2., r.y + r.h / 2.),
                    Instant::now(),
                );
            }
            crate::recent::record(&mut self.quick, &emoji);
            if crate::recent::save(&crate::config::data_dir(), self.me(), &self.quick).is_err() {
                self.error = Some(tr!("Could not save recent emoji").into());
            }
            self.reacted = Some((m.uid.clone(), emoji.clone(), Instant::now()));
            self.send(Cmd::React {
                moment: m.clone(),
                emoji,
            });
        }
        let text = self.reply.trim().to_owned();
        if send && !text.is_empty() {
            self.reply.clear();
            self.send(Cmd::Send {
                receiver: m.user.clone(),
                text,
                moment_uid: Some(m.uid.clone()),
            });
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn emoji_tabs_hold_only_emoji() {
        for (label, set) in emoji_tabs() {
            let all: Vec<&str> = set.split_whitespace().collect();
            assert!(all.len() >= 30, "{label}: {}", all.len());
            assert!(all.iter().all(|e| !e.is_ascii()), "{label}");
        }
    }
}
