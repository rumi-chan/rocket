use super::*;
impl RocketApp {
    /// Three-column grid as a virtual list: only rows in view are built, so only they ask for
    /// bitmaps. A cell falls back to the full photo when that is already decoded.
    pub(super) fn grid_ui(&mut self, ui: &mut Ui<'_>) {
        let list: Vec<_> = self
            .shown_list()
            .iter()
            .map(|m| {
                (
                    m.uid.clone(),
                    m.thumbnail_url.clone(),
                    m.video_url.as_ref().filter(|url| !url.is_empty()).cloned(),
                )
            })
            .collect();
        if list.is_empty() {
            if !self.filtered_loading {
                self.empty_ui(ui);
            }
            return;
        }
        let mut export = None;
        let mut open = None;
        let mut last_row = 0;
        let mut load_more = false;
        let rows = list.len().div_ceil(3);
        // One more row at the end for tr!("Load more") while older pages exist.
        let (more, sent) = (
            self.shown_more(),
            if self.profile.rendered {
                self.profile.page.is_some()
            } else {
                self.load_more_sent
            },
        );
        let (cache, on_screen) = (&mut self.cache, &mut self.on_screen);
        let area = ui
            .list(rows + usize::from(more))
            .row_height(CELL + GRID_GAP)
            .fill()
            .show(|ui, row| {
                if row == rows {
                    ui.row().w_fill().pt(8).center().children(|ui| {
                        let b = ui.button(tr!("Load more")).small().outline().loading(sent);
                        load_more = b.clicked() && !sent;
                    });
                    return;
                }
                last_row = last_row.max(row);
                ui.row().gap(GRID_GAP).children(|ui| {
                    for (i, (uid, url, video)) in list.iter().enumerate().skip(row * 3).take(3) {
                        let thumb = (url.clone(), GRID_SIDE);
                        let photo = (url.clone(), SIDE);
                        let shown = match cache.get(&thumb) {
                            Some(b) => Some((thumb.clone(), b)),
                            None => cache.get(&photo).map(|b| (photo.clone(), b)),
                        };
                        on_screen.push(shown.as_ref().map_or(thumb, |(k, _)| k.clone()));
                        let (_, r) = ui.key(("cell", i, self.photo_menu.generation), |ui| {
                            let cell = ui.column().size(CELL, CELL).rounded(style::R_CELL);
                            let cell = cell.overflow_hidden().border(1, style::OUTLINE);
                            let cell = match shown {
                                Some(_) => cell.hover(|s| s.border(1, style::PRIMARY)),
                                None => cell.bg(style::CONTAINER),
                            };
                            cell.children_with_response(|ui| {
                                if let Some((_, b)) = &shown {
                                    ui.image(b).size(CELL, CELL).alt(tr!("photo"));
                                }
                                if video.is_some() {
                                    ui.row()
                                        .absolute()
                                        .top(6)
                                        .right(6)
                                        .size(22, 22)
                                        .center()
                                        .rounded_full()
                                        .bg(style::SCRIM)
                                        .children(|ui| {
                                            ui.icon(IconName::Play).size(12).aria_label("Video");
                                        });
                                }
                            })
                        });
                        let (locked, cmd) =
                            self.photo_menu.show(ui, &r, uid, url, video.as_deref());
                        self.scroll_locked |= locked;
                        if cmd.is_some() {
                            export = cmd;
                        }
                        if r.clicked() {
                            open = Some(i);
                        }
                    }
                });
            });
        if let Some(cmd) = export {
            self.send(cmd);
        }
        sync_scroll(
            ui,
            &area,
            &mut self.grid_offset,
            self.scroll_locked || self.was_locked,
        );
        self.grid_last_row = last_row;
        if load_more && self.profile.rendered {
            self.profile_page()
        } else if load_more {
            self.filter_failed = false;
            self.load_more_sent = true;
            self.send(Cmd::LoadMore);
        }
        if let Some(i) = open {
            self.index = i;
            self.grid = false;
        }
    }
}

fn sync_scroll(ui: &mut Ui<'_>, area: &cpui::Response, saved: &mut Option<f32>, locked: bool) {
    if saved.is_none() || locked || ui.scroll_metrics(area).is_none() {
        let offset = saved.unwrap_or_default();
        ui.set_scroll_offset(area, offset);
        *saved = Some(offset);
    } else {
        *saved = Some(ui.scroll_offset(area));
    }
}

#[test]
fn grid_wheel_stays_locked_until_dismissal() {
    #[derive(Default)]
    struct Grid {
        saved: Option<f32>,
        locked: bool,
        offset: f32,
    }
    impl App for Grid {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let area = ui.list(60).row_height(40.).fill().show(|ui, i| {
                ui.text(i.to_string());
            });
            sync_scroll(ui, &area, &mut self.saved, self.locked);
            self.offset = ui.scroll_offset(&area);
        }
    }
    let mut app = Grid::default();
    let mut ctx = cpui::Context::new(cpui::Theme::dark());
    let mut surface = cpui::Offscreen::new(W, H, 1.).unwrap();
    ctx.input.pointer = Some((80., 80.));
    ctx.frame(&mut surface, &mut app);
    for locked in [true, false] {
        app.locked = locked;
        ctx.input.scroll = 100.;
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut app);
        }
        assert_eq!(app.offset == 0., locked);
    }
}

#[test]
fn profile_grid_restores_after_absent_frames() {
    struct Grid {
        visible: bool,
        saved: Option<f32>,
    }
    impl App for Grid {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            if self.visible {
                let area = ui.list(60).row_height(40.).fill().show(|ui, i| {
                    ui.text(i.to_string());
                });
                sync_scroll(ui, &area, &mut self.saved, false);
            }
        }
    }
    let mut app = Grid {
        visible: true,
        saved: None,
    };
    let mut ctx = cpui::Context::new(cpui::Theme::dark());
    let mut surface = cpui::Offscreen::new(W, H, 1.).unwrap();
    ctx.input.pointer = Some((80., 80.));
    ctx.frame(&mut surface, &mut app);
    ctx.input.scroll = 140.;
    for _ in 0..4 {
        ctx.frame(&mut surface, &mut app);
    }
    let before = app.saved.unwrap();
    assert!(before > 0.);
    app.visible = false;
    for _ in 0..5 {
        ctx.frame(&mut surface, &mut app);
    }
    app.visible = true;
    for _ in 0..3 {
        ctx.frame(&mut surface, &mut app);
    }
    assert_eq!(app.saved, Some(before));
}
