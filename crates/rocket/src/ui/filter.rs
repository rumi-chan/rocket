use super::*;
fn filter_label(uid: &str, me: &str, name: &str) -> String {
    if uid == me { tr!("You") } else { name }.to_owned()
}
#[test]
fn own_filter_label() {
    assert_eq!(filter_label("u", "u", "Rumi"), tr!("You"));
    assert_eq!(filter_label("v", "u", "V"), "V");
}
impl RocketApp {
    pub(super) fn set_filter(&mut self, f: Option<String>) {
        if f == self.filter {
            return;
        }
        self.filtered_loading = f.is_some();
        self.filter_failed = false;
        self.filter = f.clone();
        self.filtered_order.invalidate();
        self.filtered.clear();
        self.filtered_more = false;
        self.index = 0;
        self.wheel = 0.;
        self.grid_offset = None;
        self.load_more_sent = false;
        self.send(Cmd::Filter(f));
    }

    pub(super) fn top_bar(&mut self, ui: &mut Ui<'_>) {
        let on_photos = !self.chat && !self.settings && !self.grid;
        let on_grid = !self.chat && !self.settings && self.grid;
        let on_chat = self.chat && !self.settings;
        let filter_name = self
            .filter
            .as_deref()
            .map_or(tr!("Everyone").to_owned(), |u| {
                filter_label(u, self.me(), &self.name_of(u))
            });
        let (mut go_photos, mut go_grid, mut go_chat) = (false, false, false);
        let mut pick: Option<Option<String>> = None;

        ui.row()
            .w_fill()
            .h(BAR_H)
            .gap(6)
            .items_center()
            .children(|ui| {
                self.account_menu(ui);
                ui.spacer();
                let group = ui.row().h(BAR_H).gap(2).p(2).items_center().rounded_full();
                let group = group.bg(style::CONTAINER).border(1, style::OUTLINE);
                group.children(|ui| {
                    // Ảnh, with the filter menu while it is the open tab.
                    style::tab(ui, on_photos).children(|ui| {
                        let (_, r) = ui.row().px(4).children_with_response(|ui| {
                            tab_label(ui, tr!("Photo"), on_photos);
                        });
                        go_photos = r.clicked() && !on_photos;
                        if on_photos {
                            divider_v(ui);
                            let trigger = filter_trigger(ui, &filter_name, IconName::ChevronDown);
                            pick = pick.take().or(self.friend_menu(ui, &trigger));
                        }
                    });
                    // Lưới: the filter shows there as a chip with ✕ while the grid is open.
                    style::tab(ui, on_grid).children(|ui| {
                        let (_, r) = ui.row().px(4).children_with_response(|ui| {
                            tab_label(ui, tr!("Grid"), on_grid);
                        });
                        go_grid = r.clicked() && !on_grid;
                        if on_grid {
                            divider_v(ui);
                            if self.filter.is_some() {
                                let clear = filter_trigger(ui, &filter_name, IconName::Close);
                                if clear.clicked() {
                                    pick = Some(None);
                                }
                            } else {
                                let trigger =
                                    filter_trigger(ui, &filter_name, IconName::ChevronDown);
                                pick = pick.take().or(self.friend_menu(ui, &trigger));
                            }
                        }
                    });
                });
                let n = self.unread_convs;
                let label = if n > 0 {
                    format!("Chat ({n})")
                } else {
                    "Chat".into()
                };
                let chat = style::tab(ui, on_chat).bg(if on_chat {
                    style::HIGHEST
                } else {
                    style::CONTAINER
                });
                let (_, r) = chat
                    .h(BAR_H)
                    .px(10)
                    .border(1, style::OUTLINE)
                    .children_with_response(|ui| {
                        tab_label(ui, &label, on_chat);
                    });
                go_chat = r.clicked();
                ui.spacer();
                if camera(ui) {
                    self.composer.open = true;
                    self.photo_menu.dismiss();
                    self.photo_menu.notice = None;
                    if self.chat {
                        self.set_chat(false);
                    }
                    self.settings = false;
                }
            });
        if go_photos || go_grid {
            self.settings = false;
            if self.chat {
                self.set_chat(false);
            }
            self.grid = go_grid;
        }
        if go_chat {
            self.settings = false;
            if !self.chat {
                self.set_chat(true);
            }
        }
        if let Some(f) = pick {
            self.set_filter(f);
        }
    }

    /// The friend menu under `trigger`. Returns the choice made this frame, if any.
    pub(super) fn friend_menu(
        &mut self,
        ui: &mut Ui<'_>,
        trigger: &cpui::Response,
    ) -> Option<Option<String>> {
        let mut pick = None;
        let current = self.filter.clone();
        ui.popover(trigger).w(220).children(|ui| {
            self.scroll_locked = true;
            ui.scroll().w_fill().max_h(320).children(|ui| {
                if menu_row(ui, current.is_none(), |ui| {
                    ui.icon(IconName::Users).size(16);
                    ui.text(tr!("Everyone")).text_size(13).font_medium();
                }) {
                    pick = Some(None);
                }
                ui.row()
                    .w_fill()
                    .h(1)
                    .my(4)
                    .bg(style::OUTLINE)
                    .children(|_| {});
                let order = friend_order(&self.friends, &self.moments, &self.users);
                let me = self.me().to_owned();
                for uid in
                    std::iter::once(me.clone()).chain(order.into_iter().filter(|uid| uid != &me))
                {
                    let user = self.users.get(&uid).cloned();
                    let name = filter_label(&uid, &me, &self.name_of(&uid));
                    let avatar = self.avatar_of(user.as_ref());
                    let on = current.as_deref() == Some(uid.as_str());
                    if menu_row(ui, on, |ui| {
                        match &avatar {
                            Some(b) => ui.avatar(&name).image(b).size(24),
                            None => ui.avatar(&name).size(24),
                        };
                        ui.text(&name).text_size(13).font_medium().truncate();
                    }) {
                        pick = Some(Some(uid));
                    }
                }
            });
            if pick.is_some() {
                ui.close_popover();
            }
        });
        pick
    }
}
