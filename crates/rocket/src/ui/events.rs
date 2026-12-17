use super::*;
impl RocketApp {
    pub(super) fn on_event(&mut self, e: Event) {
        match e {
            #[cfg(target_os = "macos")]
            Event::Social(..) | Event::ReplyFailed(..) | Event::WidgetHistory(..) => {}
            #[cfg(windows)]
            Event::Social(key, sender, reaction) => self.social_alert(key, sender, reaction),
            #[cfg(windows)]
            Event::ReplyFailed(key) => self.reply_failed(key),
            #[cfg(windows)]
            Event::WidgetHistory(k, items) => self.widget.history(k, items),
            Event::Posted(k, result) => self.posted(k, result),
            Event::UsersLimited(session, seconds) => {
                if self.photo_menu.accepts(&session) {
                    crate::log::line(&format!("fetchUsers rate limited; retry in {seconds}s"));
                }
            }
            Event::Profile(k, user, limited) => {
                if self.profile.info.as_ref().is_some_and(|a| a.accepts(&k)) {
                    self.profile.info = None;
                    self.profile.info_failed = user.is_none();
                    self.profile.message = None;
                    if let Some(u) = user {
                        self.users.insert(u.uid.clone(), u);
                    } else if limited {
                        self.profile.message = Some(tr!(
                            "Locket has limited profile requests. Rocket will retry."
                        ));
                    } else {
                        self.profile.message = Some(tr!("Could not load profile"))
                    }
                }
            }
            Event::ProfilePage(k, page) => {
                if self.profile.page.as_ref().is_some_and(|a| a.accepts(&k)) {
                    self.profile.page = None;
                    self.profile.failed = page.is_none();
                    if let Some((items, next)) = page {
                        self.profile.order.invalidate();
                        self.profile.pages.append(items, next)
                    }
                }
            }
            Event::Activity(k, s, data) => {
                self.activity.finish(k, s, data);
            }
            Event::SavedName(k, confirmed, user) => {
                if self.profile.saving.as_ref().is_some_and(|a| a.accepts(&k)) {
                    self.profile.saving = None;
                    self.profile.message = Some(if !confirmed {
                        tr!("Name change unconfirmed")
                    } else if user.is_none() {
                        tr!("Sent, but could not reload profile")
                    } else if user.as_ref().is_some_and(|u| {
                        u.first_name.trim() != self.profile.editor.first.trim()
                            || u.last_name.trim() != self.profile.editor.last.trim()
                    }) {
                        tr!("Name not synced. Reopen Profile to check.")
                    } else {
                        tr!("Name saved")
                    });
                    if let Some(u) = user {
                        self.users.insert(u.uid.clone(), u);
                    }
                    if confirmed
                        && let Some(u) = self.me.as_ref().and_then(|id| self.users.get_mut(id))
                    {
                        u.first_name = self.profile.editor.first.trim().to_owned();
                        u.last_name = self.profile.editor.last.trim().to_owned();
                    }
                }
            }
            Event::Exported { session, result } => self.photo_menu.finish(session, result),
            Event::NeedLogin(msg) => {
                let initial_login = self.me.is_none() && self.login.is_none() && !self.visible;
                #[cfg(windows)]
                {
                    self.alerts = Default::default();
                }
                #[cfg(windows)]
                {
                    self.widget = Default::default();
                }
                self.main_want.clear();
                self.on_screen.clear();
                self.deleted.clear();
                #[cfg(windows)]
                {
                    self.playback = Default::default();
                }
                self.composer = Default::default();
                self.photo_menu.reset(None);
                self.users.clear();
                self.avatar_versions.clear();
                self.profile = Default::default();
                self.activity = Default::default();
                let id = self.login.take().map(|f| f.id).unwrap_or_default();
                self.login = Some(LoginForm {
                    id,
                    error: msg,
                    ..LoginForm::default()
                });
                self.me = None;
                self.quick = crate::recent::defaults();
                self.flights = Default::default();
                self.reacted = None;
                self.reply.clear();
                self.feed_order.invalidate();
                self.unread_moments.take();
                self.moments.clear();
                self.cache.clear();
                self.last_want.clear();
                self.failed.clear();
                self.prefetched.clear();
                self.grid = false;
                self.grid_offset = None;
                self.index = 0;
                self.settings = false;
                self.chat = false;
                self.filter = None;
                self.friends.clear();
                self.filtered_order.invalidate();
                self.filtered.clear();
                self.filtered_more = false;
                self.filtered_loading = false;
                self.filter_failed = false;
                self.convs.clear();
                self.open_conv = None;
                self.msgs.clear();
                if initial_login {
                    if let Some(rect) = self.tray.rect() {
                        self.show_at(rect, PopupOrigin::Tray);
                    } else {
                        self.show = true;
                        self.visible = true;
                        self.opened(PopupOrigin::Tray);
                    }
                }
            }
            Event::LoggedIn { uid, session } => {
                #[cfg(windows)]
                {
                    self.playback = Default::default();
                }
                self.photo_menu.reset(Some(session));
                self.users.clear();
                self.avatar_versions.clear();
                self.quick = crate::recent::load(&crate::config::data_dir(), &uid);
                self.me = Some(uid);
                #[cfg(windows)]
                self.load_alerts();
                #[cfg(windows)]
                self.load_widget();
                self.profile = Default::default();
                self.activity = Default::default();
                self.fetch_profile();
                self.login = None;
                self.error = None;
                // The worker saved state.json before saying so; pick up its seen set.
                self.unread_moments.take();
                self.seen = Persisted::load().seen;
                if std::mem::take(&mut self.launch_editor) {
                    self.open_profile();
                    self.start_editing();
                    if let Some(rect) = self.tray.rect() {
                        self.show_at(rect, PopupOrigin::EditProfile)
                    } else {
                        self.show = true;
                        self.visible = true;
                        self.opened(PopupOrigin::EditProfile);
                    }
                }
            }
            Event::Moments { items, more } => {
                self.feed_order.invalidate();
                self.unread_moments.take();
                self.moments = items;
                self.more = more;
                if self.filter.is_none() {
                    self.load_more_sent = false;
                }
                self.error = None;
                prune_seen(&mut self.seen, self.moments.iter().chain(&self.filtered));
                let n = self.shown_list().len();
                self.index = feed::visible_index(self.index, n);
            }
            Event::Deleted(d) => {
                self.feed_order.invalidate();
                self.filtered_order.invalidate();
                self.profile.order.invalidate();
                self.unread_moments.take();
                self.deleted = d;
                self.index = feed::visible_index(self.index, self.shown_list().len());
            }
            Event::Friends(f) => self.friends = f,
            Event::FilterFailed { author } => {
                if accept_filtered(self.filter.as_deref(), &author) {
                    self.filtered_loading = false;
                    self.filter_failed = true;
                    self.load_more_sent = false;
                }
            }
            Event::FilteredMoments {
                author,
                items,
                more,
            } => {
                if accept_filtered(self.filter.as_deref(), &author) {
                    self.filtered_order.invalidate();
                    self.filtered = items;
                    self.filtered_more = more;
                    self.filtered_loading = false;
                    self.filter_failed = false;
                    self.load_more_sent = false;
                    let n = self.shown_list().len();
                    self.index = feed::visible_index(self.index, n);
                }
            }
            Event::Users(session, us) => {
                if !self.photo_menu.accepts(&session) {
                    return;
                }
                for (at, u) in us {
                    if let Some(url) = &u.profile_picture_url {
                        let latest = self.avatar_versions.entry(url.clone()).or_default();
                        *latest = (*latest).max(at);
                    }
                    if self.me() == u.uid && self.profile.info_failed {
                        self.profile.info_failed = false;
                        self.profile.message = None;
                    }
                    self.users.insert(u.uid.clone(), u);
                }
            }
            Event::Conversations(mut cs) => {
                cs.sort_by_key(|c| std::cmp::Reverse(c.last_at_ms));
                #[cfg(windows)]
                self.message_alerts(&cs);
                self.unread_convs = cs.iter().filter(|c| self.is_unread(c)).count();
                // A message that lands in the open chat is read on arrival.
                let open = self.open_conv.as_deref();
                if self
                    .profile
                    .chat_visible(self.visible, self.chat, self.settings)
                    && let Some(c) = cs.iter().find(|c| Some(c.uid.as_str()) == open)
                    && self.is_unread(c)
                {
                    self.send(Cmd::MarkRead(c.uid.clone()));
                }
                self.convs = cs;
            }
            Event::Messages {
                conversation,
                mut items,
            } => {
                if self.open_conv.as_deref() == Some(conversation.as_str()) {
                    items.reverse();
                    self.msgs = items;
                }
            }
            Event::ImageReady {
                session,
                url,
                side,
                profile_at,
                bitmap,
            } => {
                // Results that land after a logout belong to the old session: drop them.
                if self.photo_menu.accepts(&session) {
                    self.cache.insert((url, side), bitmap, profile_at);
                }
            }
            Event::ImageFailed { session, url, side } => {
                if !self.photo_menu.accepts(&session) {
                    return;
                }
                self.failed.insert((url, side), Instant::now());
            }
            Event::Cached { session, url } => {
                if !self.photo_menu.accepts(&session) {
                    return;
                }
                self.prefetched.insert(url);
            }
            Event::Online(on) => self.online = on,
            Event::SendFailed { text } => {
                let input = if self.open_conv.is_some() {
                    &mut self.chat_input
                } else {
                    &mut self.reply
                };
                if input.is_empty() {
                    *input = text;
                }
            }
            Event::Error(m) => {
                if let Some(f) = self.login.as_mut() {
                    f.busy = false;
                    f.error = Some(m);
                } else {
                    self.error = Some(m);
                }
            }
        }
    }
}
