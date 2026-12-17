use super::*;
/// Photo a chat message replies to, drawn above the text; decoded at the grid size so the two
/// share one cached bitmap.
const REPLY_PHOTO: f32 = 140.0;
impl RocketApp {
    pub(super) fn is_unread(&self, c: &Conversation) -> bool {
        !c.is_read && c.last_sender.as_deref() != Some(self.me())
    }

    pub(super) fn set_chat(&mut self, on: bool) {
        self.chat = on;
        self.send(Cmd::ChatTab(on));
        if !on {
            self.open_chat(None);
        }
    }

    pub(super) fn open_chat(&mut self, uid: Option<String>) {
        self.msgs.clear();
        self.chat_input.clear();
        if let Some(u) = &uid {
            self.send(Cmd::MarkRead(u.clone()));
        }
        self.open_conv = uid.clone();
        self.send(Cmd::OpenConversation(uid));
    }

    /// The member of `c` who is not me.
    pub(super) fn other(&self, c: &Conversation) -> Option<User> {
        let me = self.me();
        c.members
            .iter()
            .find(|m| m.as_str() != me)
            .and_then(|m| self.users.get(m).cloned())
    }

    pub(super) fn chat_ui(&mut self, ui: &mut Ui<'_>) {
        if self.open_conv.is_some() {
            self.conversation_ui(ui);
            return;
        }
        if self.convs.is_empty() {
            ui.column().w_fill().pt(120).items_center().children(|ui| {
                ui.text(tr!("No messages yet")).muted();
            });
            return;
        }
        let convs = self.convs.clone();
        let mut open = None;
        let card = ui
            .column()
            .w_fill()
            .fill()
            .rounded(style::R_MENU)
            .overflow_hidden();
        let card = card.bg(style::CONTAINER).border(1, style::OUTLINE);
        card.children(|ui| {
            ui.list(convs.len()).row_height(61).fill().show(|ui, i| {
                let c = &convs[i];
                let other = self.other(c);
                let name = other
                    .as_ref()
                    .map_or("…".to_owned(), |u| u.first_name.clone());
                let avatar = self.avatar_of(other.as_ref());
                let unread = self.is_unread(c);
                let mine = c.last_sender.as_deref() == Some(self.me());
                let last = c.last_body.clone().unwrap_or_default();
                let last = if mine {
                    tr_format!("You: {last}", "Bạn: {last}")
                } else {
                    last
                };
                let when = ago_short(now_ms(), c.last_at_ms);
                let mut clicked = false;
                ui.column().w_fill().children(|ui| {
                    let row = ui
                        .row()
                        .w_fill()
                        .h(60)
                        .gap(style::GAP)
                        .px(12)
                        .items_center();
                    let (_, r) = row
                        .hover(|s| s.bg(style::HOVER))
                        .children_with_response(|ui| {
                            match &avatar {
                                Some(b) => ui.avatar(&name).image(b).size(40),
                                None => ui.avatar(&name).size(40),
                            };
                            ui.column().w_fill().gap(2).children(|ui| {
                                ui.text(&name).text_size(13).font_semibold().truncate();
                                let t = ui.text(&last).text_size(12).truncate();
                                if !unread {
                                    t.text_color(style::TEXT_MUTED);
                                }
                            });
                            ui.column().items_end().gap(6).children(|ui| {
                                ui.text(&when).text_size(12).muted().tabular_nums(true);
                                if unread {
                                    let dot = ui.row().size(6, 6).rounded_full().bg(style::PRIMARY);
                                    dot.children(|_| {});
                                }
                            });
                        });
                    if i + 1 < convs.len() {
                        ui.row().w_fill().h(1).bg(style::DIVIDER).children(|_| {});
                    }
                    clicked = r.clicked();
                });
                if clicked {
                    open = Some(c.uid.clone());
                }
            })
        });
        if open.is_some() {
            self.open_chat(open);
        }
    }

    pub(super) fn conversation_ui(&mut self, ui: &mut Ui<'_>) {
        let conv = self
            .convs
            .iter()
            .find(|c| Some(&c.uid) == self.open_conv.as_ref())
            .cloned();
        let other = conv.as_ref().and_then(|c| self.other(c));
        let name = other
            .as_ref()
            .map_or("…".to_owned(), |u| u.first_name.clone());
        let avatar = self.avatar_of(other.as_ref());
        let mut back = false;
        ui.row().w_fill().gap(10).items_center().children(|ui| {
            back = nav_button(ui, IconName::ChevronLeft, true, tr!("Back"));
            match &avatar {
                Some(b) => ui.avatar(&name).image(b).size(32),
                None => ui.avatar(&name).size(32),
            };
            ui.text(&name).text_size(15).font_semibold().truncate();
        });
        if back {
            self.open_chat(None);
            return;
        }

        let msgs = self.msgs.clone();
        let me = self.me().to_owned();
        ui.list(msgs.len())
            .estimated_row_height(36)
            .stick_to_end()
            .fill()
            .row_key(|i| msgs[i].uid.clone())
            .show(|ui, i| {
                let m = &msgs[i];
                let mine = m.sender == me;
                let thumb = m.thumbnail_url.clone().and_then(|u| {
                    let key = (u, GRID_SIDE);
                    self.on_screen.push(key.clone());
                    self.cache.get(&key)
                });
                // A reply to a photo shows the photo above the text, on the sender's side.
                let col = ui.column().w_fill().py(2).gap(4);
                let col = if mine {
                    col.items_end()
                } else {
                    col.items_start()
                };
                col.children(|ui| {
                    if m.reply_moment.is_some() {
                        let cell = ui
                            .column()
                            .size(REPLY_PHOTO, REPLY_PHOTO)
                            .rounded(style::R_MENU)
                            .overflow_hidden()
                            .bg(style::CONTAINER);
                        cell.children(|ui| {
                            if let Some(b) = &thumb {
                                ui.image(b).size(REPLY_PHOTO, REPLY_PHOTO).alt(tr!("photo"));
                            }
                        });
                    }
                    let bubble = ui
                        .column()
                        .style(Style::column().max_w(230))
                        .px(12)
                        .py(8)
                        .rounded(style::R_BUBBLE);
                    let bubble = if mine {
                        bubble.bg(style::PRIMARY).text_color(style::ON_PRIMARY)
                    } else {
                        bubble.bg(style::HIGH)
                    };
                    bubble.children(|ui| {
                        ui.text(&m.body);
                    });
                });
            });

        let mut send = false;
        let bar = ui.row().w_fill().px(14).py(8).items_center().rounded_full();
        let bar = bar.bg(style::CONTAINER).border(1, style::OUTLINE);
        bar.children(|ui| {
            send = ui
                .text_input(&mut self.chat_input)
                .placeholder(tr!("Message..."))
                .unframed()
                .w_fill()
                .autofocus()
                .response()
                .submitted();
        });
        let text = self.chat_input.trim().to_owned();
        if send
            && !text.is_empty()
            && let Some(receiver) = other.map(|u| u.uid)
        {
            self.chat_input.clear();
            self.send(Cmd::Send {
                receiver,
                text,
                moment_uid: None,
            });
        }
    }
}
