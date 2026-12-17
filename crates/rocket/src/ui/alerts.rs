//! Notification policy and navigation live on the UI thread. Never trust a recipient
//! or conversation ID supplied by a toast, only an outstanding local token.
use super::*;
use crate::{
    activity::RequestKey,
    notifications::{Action, Service, Toast},
};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Prefs {
    enabled: bool,
    previews: bool,
    muted: HashSet<String>,
}

enum Target {
    Test,
    Photo(String),
    Chat(String, String),
    Invite,
    Failure,
}
struct Pending {
    token: String,
    target: Target,
    created: Instant,
}
#[derive(Default)]
pub(super) struct Alerts {
    prefs: Prefs,
    pub(super) panel: bool,
    service: Option<Service>,
    key: Option<RequestKey>,
    pending: VecDeque<Pending>,
    inbox: Inbox,

    failed: bool,
}

impl Alerts {
    fn accepts(&self, key: &RequestKey) -> bool {
        self.key.as_ref().is_some_and(|k| k.accepts(key))
    }
    fn take(&mut self, id: &str) -> Option<Target> {
        let i = self.pending.iter().position(|p| p.token == id)?;
        self.pending
            .remove(i)
            .filter(|p| p.created.elapsed() < Duration::from_secs(3600))
            .map(|p| p.target)
    }
    fn publish(&mut self, target: Target, title: String, body: String) {
        let Some(svc) = self.service.as_ref() else {
            return;
        };
        let Ok(guid) = windows::core::GUID::new() else {
            return;
        };
        let token = format!("{guid:?}");
        let reply = self.prefs.previews && matches!(target, Target::Chat(..));
        if svc.show(Toast {
            token: token.clone(),
            title,
            body,
            reply,
        }) {
            if self.pending.len() >= 64 {
                self.pending.pop_front();
            }
            self.pending.push_back(Pending {
                token,
                target,
                created: Instant::now(),
            });
        } else {
            self.failed = true;
        }
    }
}
fn path(uid: &str) -> std::path::PathBuf {
    let id: String = uid.bytes().map(|b| format!("{b:02x}")).collect();
    crate::config::data_dir().join(format!("notifications-{id}.json"))
}

// Snapshot cutoffs never move backwards when items are removed, paged or replayed.
fn advance(mark: &mut Option<i64>, latest: Option<i64>) -> Option<i64> {
    mark.replace(mark.unwrap_or(0).max(latest.unwrap_or(0)))
}

#[derive(Default)]
struct Inbox {
    dates: HashMap<String, i64>,
    newest: Option<i64>,
}
impl Inbox {
    // A delayed update to one thread may precede the newest message in another.
    fn update<'a>(&mut self, items: &'a [Conversation]) -> Vec<&'a Conversation> {
        let previous = advance(&mut self.newest, items.iter().map(|c| c.last_at_ms).max());
        let mut changed = Vec::new();
        self.dates
            .retain(|id, _| items.iter().any(|c| &c.uid == id));
        for c in items {
            let time = self
                .dates
                .entry(c.uid.clone())
                .or_insert_with(|| c.last_at_ms.min(previous.unwrap_or(c.last_at_ms)));
            if c.last_at_ms > *time {
                changed.push(c);
                *time = c.last_at_ms;
            }
        }
        changed
    }
}

impl RocketApp {
    pub(super) fn load_alerts(&mut self) {
        self.alerts = Alerts::default();
        self.alerts.prefs = std::fs::read(path(self.me()))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        if self.alerts.prefs.enabled {
            self.start_alerts();
        }
    }
    fn start_alerts(&mut self) {
        let Some(session) = self.photo_menu.session.clone() else {
            return;
        };
        let key = RequestKey::new(session, None);
        let slot = self.waker_slot.clone();
        self.alerts.service = Some(Service::start(move || {
            if let Ok(lock) = slot.lock()
                && let Some(w) = lock.as_ref()
            {
                w.wake();
            }
        }));
        self.alerts.key = Some(key.clone());
        let ids = self
            .visible_list()
            .iter()
            .filter(|m| m.user == self.me() && m.group_id.is_none())
            .take(3)
            .map(|m| m.uid.clone())
            .collect();
        self.send(Cmd::Notifications(Some(key), ids));
    }
    fn allowed(&self, uid: &str) -> bool {
        self.alerts.key.as_ref().is_some_and(RequestKey::active)
            && !uid.is_empty()
            && uid != self.me()
            && !self.alerts.prefs.muted.contains(uid)
            && !self.friends.iter().any(|f| f.uid == uid && f.hidden)
    }
    fn sender(&self, id: &str) -> String {
        if self.alerts.prefs.previews && self.users.contains_key(id) {
            self.name_of(id)
        } else {
            "Rocket".into()
        }
    }

    pub(super) fn message_alerts(&mut self, items: &[Conversation]) {
        for c in self.alerts.inbox.update(items) {
            let Some(sender) = c.last_sender.as_deref() else {
                continue;
            };
            if !self.allowed(sender)
                || !self.is_unread(c)
                || !direct(c, self.me(), sender)
                || (self
                    .profile
                    .chat_visible(self.visible, self.chat, self.settings)
                    && self.open_conv.as_ref() == Some(&c.uid))
            {
                continue;
            }
            let body = c
                .last_body
                .as_deref()
                .filter(|s| self.alerts.prefs.previews && !s.trim().is_empty())
                .unwrap_or(tr!("You have a new message"));
            self.alerts.publish(
                Target::Chat(c.uid.clone(), sender.to_owned()),
                self.sender(sender),
                body.into(),
            );
        }
    }

    pub(super) fn social_alert(
        &mut self,
        key: RequestKey,
        sender: String,
        reaction: Option<(String, String)>,
    ) {
        if !self.alerts.accepts(&key) || !self.allowed(&sender) {
            return;
        }
        let title = self.sender(&sender);
        if let Some((id, emoji)) = reaction {
            if self.deleted.contains(&id) {
                return;
            }
            let body = if self.alerts.prefs.previews {
                tr_format!(
                    "Reacted to your photo with {emoji}",
                    "Đã thả {emoji} vào ảnh của bạn"
                )
            } else {
                tr!("New reaction to your photo").to_owned()
            };
            self.alerts.publish(Target::Photo(id), title, body);
        } else {
            self.alerts.publish(
                Target::Invite,
                title,
                tr!("You have a new friend request").into(),
            );
        }
    }
    pub(super) fn reply_failed(&mut self, key: RequestKey) {
        if self.alerts.accepts(&key) {
            self.alerts.publish(
                Target::Failure,
                "Rocket".into(),
                tr!("Delivery unconfirmed. Check Chat before sending again.").into(),
            );
        }
    }

    pub(super) fn notification_actions(&mut self) {
        while let Some(action) = self
            .alerts
            .service
            .as_ref()
            .and_then(|s| s.actions.try_recv().ok())
        {
            let Some(key) = self.alerts.key.clone().filter(RequestKey::active) else {
                continue;
            };
            let id = match &action {
                Action::Failed => {
                    self.alerts.failed = true;
                    continue;
                }
                Action::Open(id) | Action::Reply(id, _) => id,
            };
            let Some(target) = self.alerts.take(id) else {
                continue;
            };
            if let Target::Chat(conv, person) = &target
                && (!self.allowed(person)
                    || !self
                        .convs
                        .iter()
                        .any(|c| c.uid == *conv && direct(c, self.me(), person)))
            {
                continue;
            }
            if let Action::Reply(_, text) = action {
                if let Target::Chat(_, person) = target
                    && self.alerts.prefs.previews
                    && !text.trim().is_empty()
                {
                    self.send(Cmd::QuickReply(key, person, text));
                }
                continue;
            }
            let editing = self.composer.open
                || self.profile.editing
                || !self.chat_input.is_empty()
                || !self.reply.is_empty();
            if !editing {
                self.settings = false;
                self.profile.open = false;
                self.photo_menu.dismiss();
                match target {
                    Target::Photo(id) => {
                        let index = self.visible_list().iter().position(|m| m.uid == id);
                        if let Some(index) = index {
                            if self.chat {
                                self.set_chat(false);
                            }
                            self.grid = false;
                            self.set_filter(None);
                            self.index = index;
                        } else {
                            self.error = Some(tr!("This photo is no longer in your feed").into());
                        }
                    }
                    Target::Chat(id, _) => {
                        self.set_chat(true);
                        self.open_chat(Some(id));
                    }
                    Target::Test => {
                        self.alerts.panel = true;
                        self.settings = true;
                    }
                    Target::Invite => {
                        self.error = Some(tr!("Open Friends in Locket to see the request").into())
                    }
                    Target::Failure => {
                        self.set_chat(true);
                        self.open_chat(None);
                    }
                }
            }
            if let Some(rect) = self.tray.rect() {
                self.show_at(rect, PopupOrigin::Widget);
            } else {
                self.visible = true;
                self.show = true;
                self.opened(PopupOrigin::Widget);
            }
        }
    }

    pub(super) fn notification_settings(&mut self, ui: &mut Ui<'_>) {
        let mut prefs = self.alerts.prefs.clone();
        let mut test = false;
        ui.column().fill().gap(12).children(|ui| {
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                if ui.button("‹").small().ghost().clicked() {
                    self.alerts.panel = false;
                }
                ui.text(tr!("Windows notifications"))
                    .font_semibold()
                    .text_size(16);
            });
            ui.switch(&mut prefs.enabled, tr!("Enable notifications"));
            ui.text(tr!(
                "Messages, reactions and friend requests while Rocket is running."
            ))
            .muted()
            .text_size(12);
            if prefs.enabled {
                ui.switch(&mut prefs.previews, tr!("Show previews and quick replies"));
                ui.text(tr!("Names and messages may appear on the lock screen."))
                    .muted()
                    .text_size(12);
                test = ui
                    .button(tr!("Test notification"))
                    .small()
                    .outline()
                    .clicked();
                if self.alerts.failed {
                    ui.text(tr!("Could not show notification. Check Windows settings."))
                        .text_size(12)
                        .text_color(style::ERROR);
                }
                ui.text(tr!("Mute notifications by person"))
                    .font_semibold()
                    .text_size(13);
                ui.scroll().fill().children(|ui| {
                    for id in friend_order(&self.friends, &self.moments, &self.users) {
                        let mut muted = prefs.muted.contains(&id);
                        ui.row().w_fill().py(6).children(|ui| {
                            ui.switch(&mut muted, self.name_of(&id));
                        });
                        if muted {
                            prefs.muted.insert(id);
                        } else {
                            prefs.muted.remove(&id);
                        }
                    }
                });
            }
        });
        if prefs != self.alerts.prefs {
            if !serde_json::to_vec(&prefs)
                .is_ok_and(|data| std::fs::write(path(self.me()), data).is_ok())
            {
                self.error = Some(tr!("Could not save notification settings").into());
                return;
            }
            self.alerts.pending.clear();
            self.alerts.failed = false;
            self.alerts.prefs = prefs;
            if !self.alerts.prefs.enabled {
                if let Some(key) = self.alerts.key.take() {
                    key.cancel();
                }
                self.alerts.service = None;
                self.send(Cmd::Notifications(None, Vec::new()));
            } else if let Some(svc) = &self.alerts.service {
                svc.clear();
            } else {
                self.start_alerts();
            }
        }
        if test {
            self.alerts.publish(
                Target::Test,
                "Rocket".into(),
                tr!("Windows notifications enabled").into(),
            );
        }
    }
}

fn direct(c: &Conversation, me: &str, other: &str) -> bool {
    me != other
        && c.members.len() == 2
        && c.members.iter().any(|id| id == me)
        && c.members.iter().any(|id| id == other)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn conv(id: &str, t: i64) -> Conversation {
        Conversation {
            uid: id.into(),
            members: vec!["me".into(), "friend".into()],
            last_sender: Some("friend".into()),
            last_body: None,
            last_at_ms: t,
            is_read: false,
        }
    }
    #[test]
    fn only_new_messages_even_if_threads_arrive_out_of_order() {
        let mut inbox = Inbox::default();
        assert!(inbox.update(&[conv("a", 10), conv("b", 4)]).is_empty());
        assert_eq!(inbox.update(&[conv("a", 10), conv("b", 5)])[0].uid, "b");
        assert!(inbox.update(&[conv("a", 9), conv("b", 4)]).is_empty());
        assert!(
            inbox
                .update(&[conv("a", 10), conv("b", 5), conv("old", 1)])
                .is_empty()
        );
        assert_eq!(inbox.update(&[conv("new", 11)]).len(), 1);
    }
    #[test]
    fn activation_is_one_shot_and_requires_current_session() {
        let mut a = Alerts::default();
        let k = RequestKey::new(crate::photo_export::Session::new(), None);
        a.key = Some(k.clone());
        assert!(a.accepts(&k));
        assert!(!a.accepts(&RequestKey::new(k.session.clone(), None)));
        a.pending.push_back(Pending {
            token: "id".into(),
            target: Target::Chat("a".into(), "friend".into()),
            created: Instant::now(),
        });
        assert!(a.take("wrong").is_none());
        assert!(matches!(a.take("id"), Some(Target::Chat(..))));
        assert!(a.take("id").is_none());
        k.session.cancel();
        assert!(!a.accepts(&k));
    }
    #[test]
    fn direct_reply_requires_exact_participants() {
        let mut c = conv("a", 1);
        assert!(direct(&c, "me", "friend"));
        assert!(!direct(&c, "me", "other"));
        c.members.push("other".into());
        assert!(!direct(&c, "me", "friend"));
    }
    #[test]
    fn inbox_cutoff_survives_empty_and_old_snapshots() {
        let mut mark = None;
        assert_eq!(advance(&mut mark, Some(12)), None);
        assert_eq!(advance(&mut mark, None), Some(12));
        assert_eq!(advance(&mut mark, Some(10)), Some(12));
        assert_eq!(advance(&mut mark, Some(15)), Some(12));
        assert_eq!(mark, Some(15));
    }
}
