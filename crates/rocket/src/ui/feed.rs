use super::*;
pub(super) fn visible_index(index: usize, len: usize) -> usize {
    index.min(len.saturating_sub(1))
}

// Both views can have a cursor even when every loaded moment is deleted.
fn request_empty_page(more: bool, sent: &mut bool, failed: bool) -> bool {
    if !should_load_more(more, *sent, failed, 0, 0) {
        return false;
    }
    *sent = true;
    true
}
impl RocketApp {
    /// Nothing to show: no photos, or the filtered friend's photos failed to load (with a retry).
    pub(super) fn empty_ui(&mut self, ui: &mut Ui<'_>) {
        let failed = self.filter.is_some() && self.filter_failed;
        let more = self.shown_more();
        if request_empty_page(more, &mut self.load_more_sent, failed) {
            self.send(Cmd::LoadMore);
        }
        let mut retry = false;
        ui.column()
            .w_fill()
            .pt(120)
            .gap(10)
            .items_center()
            .children(|ui| {
                if failed {
                    ui.text(tr!("Could not load photo")).muted();
                    retry = ui.button(tr!("Retry")).small().outline().clicked();
                } else {
                    ui.text(if more {
                        tr!("Loading photo…")
                    } else {
                        tr!("No photos")
                    })
                    .muted();
                }
            });
        if retry {
            self.filter_failed = false;
            if more {
                self.load_more_sent = true;
                self.send(Cmd::LoadMore);
                return;
            }
            self.filtered_loading = true;
            self.send(Cmd::Filter(self.filter.clone()));
        }
    }

    pub(super) fn photos_ui(&mut self, ui: &mut Ui<'_>) {
        let list = self.shown_list();
        let len = list.len();
        let index = visible_index(self.index, len);
        let moment = list.get(index).cloned();
        self.index = index;
        let Some(m) = moment else {
            if self.filtered_loading {
                // A friend was just chosen: an empty card until their photos come.
                photo_card(ui).bg(style::CONTAINER).children(|_| {});
            } else {
                self.empty_ui(ui);
            }
            return;
        };

        let mut step = 0;
        // The grid thumbnail, scaled up, stands in until the full photo is decoded.
        let photo_key = (m.thumbnail_url.clone(), SIDE);
        self.on_screen.push(photo_key.clone());
        let bitmap = self
            .cache
            .get(&photo_key)
            .or_else(|| self.cache.get(&(m.thumbnail_url.clone(), GRID_SIDE)));
        let caption = m.caption.clone().filter(|c| !c.trim().is_empty());
        let video = m
            .video_url
            .as_deref()
            .filter(|url| self.visible && !url.is_empty());
        #[cfg(windows)]
        let bitmap = video
            .and_then(|url| self.playback.frame(ui, &m.uid, url))
            .or(bitmap);
        let own = m.user == self.me();
        let (_, card) = ui.key(("photo", self.photo_menu.generation), |ui| {
            photo_card(ui)
                .bg(style::CONTAINER)
                .children_with_response(|ui| {
                    if let Some(b) = &bitmap {
                        ui.image(b).size(PHOTO, PHOTO).alt(tr!("photo"));
                    }
                    #[cfg(windows)]
                    if video.is_some() {
                        self.playback.controls(ui);
                    }
                    if let Some(c) = &caption {
                        let place = ui.row().absolute().left(16).right(16).bottom(16).center();
                        place.children(|ui| {
                            let pill = ui.column().px(16).py(8).rounded_full().bg(style::SCRIM);
                            pill.children(|ui| {
                                ui.text(c)
                                    .text_size(13)
                                    .text_align(Align::Center)
                                    .line_clamp(2);
                            });
                        });
                    }
                })
        });
        let (locked, cmd) = self
            .photo_menu
            .show(ui, &card, &m.uid, &m.thumbnail_url, video);
        self.scroll_locked |= locked;
        if let Some(cmd) = cmd {
            self.send(cmd);
        }
        let user = self.users.get(&m.user).cloned();
        let name = user
            .as_ref()
            .map_or("…".to_owned(), |u| u.first_name.clone());
        let avatar = self.avatar_of(user.as_ref());
        let when = ago(now_ms(), m.date_ms);
        let (at_start, at_end) = (self.index == 0, self.index + 1 >= len);
        ui.row()
            .w_fill()
            .h(NAV_H)
            .gap(8)
            .items_center()
            .children(|ui| {
                if nav_button(ui, IconName::ChevronLeft, !at_start, tr!("Previous photo")) {
                    step = -1;
                }
                ui.spacer();
                if !own {
                    match &avatar {
                        Some(b) => ui.avatar(&name).image(b).size(32),
                        None => ui.avatar(&name).size(32),
                    };
                }
                ui.text(if own { tr!("You") } else { &name })
                    .text_size(15)
                    .font_semibold()
                    .truncate();
                ui.text(&when).text_size(12).muted().tabular_nums(true);
                ui.spacer();
                if nav_button(ui, IconName::ChevronRight, !at_end, tr!("Next photo")) {
                    step = 1;
                }
            });
        if own {
            self.activity_ui(ui, &m)
        } else {
            self.react_reply_ui(ui, &m);
        }

        if self.visible && m.user != self.me() {
            self.mark_seen(&m.uid);
        }
        let wheel = wheel_step(
            &mut self.wheel,
            ui.input().scroll,
            self.scroll_locked || self.was_locked,
        );
        if step == 0 {
            step = wheel;
        }
        let next = (self.index as isize + step).clamp(0, len as isize - 1) as usize;
        if next != self.index {
            #[cfg(windows)]
            {
                self.playback = Default::default();
            }
            self.index = next;
            ui.request_repaint();
        }
        if self.profile.rendered {
            if should_load_more(
                self.shown_more(),
                self.profile.page.is_some(),
                self.profile.failed,
                self.index,
                len,
            ) {
                self.profile_page()
            }
            return;
        }
        let failed = self.filter.is_some() && self.filter_failed;
        if should_load_more(
            self.shown_more(),
            self.load_more_sent,
            failed,
            self.index,
            len,
        ) {
            self.load_more_sent = true;
            self.send(Cmd::LoadMore);
        }
    }
}
// Positive scroll advances to older photos. Never carry motion across a popup.
fn wheel_step(total: &mut f32, delta: f32, blocked: bool) -> isize {
    if blocked {
        *total = 0.;
        return 0;
    }
    *total += delta;
    if total.abs() < WHEEL_STEP {
        return 0;
    }
    let direction = total.signum() as isize;
    *total = 0.;
    direction
}
#[test]
fn wheel_resets_on_block() {
    let mut t = 50.;
    assert_eq!(wheel_step(&mut t, 20., true), 0);
    assert_eq!(t, 0.);
    assert_eq!(wheel_step(&mut t, 10., false), 0);
    assert_eq!(wheel_step(&mut t, 50., false), 1);
    assert_eq!(wheel_step(&mut t, -60., false), -1);
}

#[test]
fn deletion_clamps_last_photo() {
    assert_eq!(visible_index(2, 2), 1);
    assert_eq!(visible_index(2, 0), 0);
    assert_eq!(visible_index(1, 3), 1);
}

#[test]
fn deleted_page_advances_only_once_until_result() {
    let mut sent = false;
    assert!(request_empty_page(true, &mut sent, false));
    assert!(!request_empty_page(true, &mut sent, false));
    sent = false;
    assert!(!request_empty_page(true, &mut sent, true));
    assert!(!request_empty_page(false, &mut sent, false));
}
