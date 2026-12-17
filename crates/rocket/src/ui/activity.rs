use super::*;
use crate::activity::{ActivityRow, RequestKey, Source, merge_activity};
#[derive(Default)]
struct Part {
    pending: Option<RequestKey>,
    data: Option<Vec<ActivityRow>>,
    failed: bool,
    updated: Option<Instant>,
    watermark_ms: Option<i64>,
    requested_ms: i64,
}
#[derive(Default)]
struct Entry {
    views: Part,
    reactions: Part,
    rows: Vec<ActivityRow>,
}
impl Entry {
    fn part(&mut self, s: Source) -> &mut Part {
        match s {
            Source::Views => &mut self.views,
            Source::Reactions => &mut self.reactions,
        }
    }
}
#[derive(Default)]
pub(super) struct Activity {
    entries: std::collections::VecDeque<(String, Entry)>,
    current: Option<String>,
    shown: bool,
    drawer_open: bool,
    lookup: Option<RequestKey>,
    lookup_needed: bool,
}
impl Activity {
    pub(super) fn leave(&mut self) {
        self.cancel_pending();
        self.drawer_open = false;
        self.current = None;
    }
    fn cancel_pending(&mut self) {
        self.lookup_needed = false;
        if let Some(k) = self.lookup.take() {
            k.cancel();
        }
        if let Some((_, entry)) = self.entries.front_mut() {
            for part in [&mut entry.views, &mut entry.reactions] {
                if let Some(k) = part.pending.take() {
                    k.cancel()
                }
            }
        }
    }
    fn select(&mut self, id: &str) {
        if self.current.as_deref() == Some(id) {
            return;
        }
        self.leave();
        let mut e = self
            .entries
            .iter()
            .position(|(k, _)| k == id)
            .and_then(|i| self.entries.remove(i))
            .unwrap_or_default()
            .1;
        e.views.failed = false;
        e.reactions.failed = false;
        self.entries.push_front((id.to_owned(), e));
        self.entries.truncate(20);
        self.lookup_needed = true;
        self.current = Some(id.to_owned())
    }
    pub(super) fn finish(
        &mut self,
        key: RequestKey,
        source: Source,
        data: Option<Vec<ActivityRow>>,
    ) -> bool {
        let Some((_, e)) = self.entries.front_mut() else {
            return false;
        };
        let part = e.part(source);
        if !part.pending.as_ref().is_some_and(|k| k.accepts(&key)) {
            return false;
        }
        part.pending = None;
        part.failed = data.is_none();
        if let Some(mut incoming) = data {
            self.lookup_needed = true;
            part.updated = Some(Instant::now());
            if source == Source::Views {
                // Keep a small overlap while the request is in flight, deduplicating by UID.
                part.watermark_ms = Some(part.requested_ms);
                if let Some(previous) = part.data.take() {
                    incoming.extend(previous);
                    incoming = merge_activity(&incoming, &[]);
                }
            }
            part.data = Some(incoming);
        }
        e.rows = merge_activity(
            e.views.data.as_deref().unwrap_or_default(),
            e.reactions.data.as_deref().unwrap_or_default(),
        );
        true
    }
}

const SHEET: &str = "photo-activity";
fn activity_preview(rows: &[ActivityRow]) -> &[ActivityRow] {
    &rows[..rows.len().min(5)]
}
impl Entry {
    fn empty(&self) -> bool {
        [&self.views, &self.reactions]
            .iter()
            .all(|p| p.data.as_ref().is_some_and(Vec::is_empty) && !p.failed && p.pending.is_none())
    }
}
impl Activity {
    fn end_frame(&mut self, ui: &mut Ui<'_>) {
        let open = ui.is_dialog_open(SHEET);
        if !std::mem::take(&mut self.shown) {
            self.leave();
            if open {
                ui.close_dialog(SHEET)
            }
        } else if open != self.drawer_open {
            self.drawer_open = open;
            if open {
                self.lookup_needed = true;
            } else {
                // The photo and its cached preview stay selected after dismissal.
                self.cancel_pending();
            }
        }
    }
    fn user_request(&mut self, session: &crate::photo_export::Session) -> Option<Cmd> {
        if !std::mem::take(&mut self.lookup_needed) {
            return None;
        }
        let (id, entry) = self.entries.front()?;
        let rows = if self.drawer_open {
            &entry.rows[..]
        } else {
            activity_preview(&entry.rows)
        };
        if rows.is_empty() {
            return None;
        }
        let key = self
            .lookup
            .get_or_insert_with(|| RequestKey::new(session.clone(), Some(id.clone())));
        Some(Cmd::ActivityUsers(
            key.clone(),
            rows.iter().map(|r| r.uid.clone()).collect(),
        ))
    }
}
impl RocketApp {
    pub(super) fn end_activity_frame(&mut self, ui: &mut Ui<'_>) {
        self.activity.end_frame(ui);
        if let Some(session) = &self.photo_menu.session
            && let Some(cmd) = self.activity.user_request(session)
        {
            self.send(cmd);
        }
    }
    fn request_activity(&mut self, id: &str, s: Source, retry: bool) {
        let Some(session) = self.photo_menu.session.clone() else {
            return;
        };
        let part = self.activity.entries[0].1.part(s);
        if part.pending.is_some()
            || (!retry
                && (part.failed
                    || part
                        .updated
                        .is_some_and(|t| t.elapsed() < Duration::from_secs(30))))
        {
            return;
        }
        let key = RequestKey::new(session, Some(id.to_owned()));
        let since = if s == Source::Views && !retry {
            part.watermark_ms
        } else {
            None
        };
        part.requested_ms = now_ms();
        part.pending = Some(key.clone());
        part.failed = false;
        self.send(Cmd::Activity(key, s, since))
    }
    fn activity_user(&mut self, uid: &str) -> (String, Option<cpui::Bitmap>) {
        let u = self.users.get(uid).cloned();
        let name = u
            .as_ref()
            .map(|u| {
                format!("{} {}", u.first_name, u.last_name)
                    .trim()
                    .to_owned()
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| tr!("User").into());
        (name, self.avatar_of(u.as_ref()))
    }
    pub(super) fn activity_ui(&mut self, ui: &mut Ui<'_>, m: &Moment) {
        if !self.visible {
            return;
        }
        self.activity.shown = true;
        let changed = self.activity.current.as_deref() != Some(&m.uid);
        if changed {
            ui.close_dialog(SHEET);
            self.activity.select(&m.uid)
        }
        let faces = activity_preview(&self.activity.entries[0].1.rows).to_vec();
        let pressed = ui.row().w_fill().h(REPLY_H).center().children(|ui| {
            ui.row()
                .h(40)
                .px(14)
                .gap(8)
                .items_center()
                .bg(style::HIGH)
                .hover(|s| s.bg(style::HIGHEST))
                .rounded_full()
                .children_with_response(|ui| {
                    ui.text(tr!("✨ Activity")).font_semibold().text_size(15);
                    if !faces.is_empty() {
                        ui.row()
                            .size(8 + 20 * faces.len() as i32, 28)
                            .children(|ui| {
                                for (i, r) in faces.iter().enumerate() {
                                    let (name, b) = self.activity_user(&r.uid);
                                    ui.row()
                                        .absolute()
                                        .left(i as f32 * 20.)
                                        .size(28, 28)
                                        .center()
                                        .rounded_full()
                                        .bg(style::HIGH)
                                        .children(|ui| {
                                            match &b {
                                                Some(b) => ui.avatar(&name).image(b).size(25),
                                                None => ui.avatar(&name).size(25),
                                            };
                                        });
                                }
                            });
                    }
                })
                .1
                .clicked()
        });
        if pressed {
            ui.open_dialog(SHEET)
        }
        if changed || pressed {
            for s in [Source::Views, Source::Reactions] {
                self.request_activity(&m.uid, s, false)
            }
        }
        self.scroll_locked |= ui.is_dialog_open(SHEET);
        ui.drawer(SHEET).w(W).title(tr!("Activity")).children(|ui| {
            self.scroll_locked = true;
            let e = &self.activity.entries[0].1;
            let count = e.rows.len();
            let empty = e.empty();
            let loading = e.views.pending.is_some() || e.reactions.pending.is_some();
            let failures = [
                (Source::Views, e.views.failed, tr!("Retry views")),
                (
                    Source::Reactions,
                    e.reactions.failed,
                    tr!("Retry reactions"),
                ),
            ];
            ui.column().w_fill().gap(4).children(|ui| {
                for (s, failed, label) in failures {
                    if failed && ui.button(label).small().outline().clicked() {
                        self.request_activity(&m.uid, s, true)
                    }
                }
                if loading {
                    ui.text(tr!("Loading activity…")).text_size(12).muted();
                }
                if empty {
                    ui.text(tr!("No activity yet")).muted();
                }
            });
            if count > 0 {
                ui.column().w_fill().h(246).children(|ui| {
                    ui.list(count).row_height(60).fill().show(|ui, i| {
                        let row = self.activity.entries[0].1.rows[i].clone();
                        let (name, b) = self.activity_user(&row.uid);
                        ui.row()
                            .h(60)
                            .w_fill()
                            .gap(12)
                            .items_center()
                            .children(|ui| {
                                match &b {
                                    Some(b) => ui.avatar(&name).image(b).size(42),
                                    None => ui.avatar(&name).size(42),
                                };
                                ui.column().w_fill().gap(3).children(|ui| {
                                    ui.text(name).text_size(15).font_semibold().truncate();
                                    ui.text(if row.viewed {
                                        tr!("Seen! ✨")
                                    } else {
                                        tr!("Reacted")
                                    })
                                    .text_size(13)
                                    .muted();
                                });
                                if let Some(emoji) = row.emoji {
                                    ui.text(emoji).text_size(24).truncate();
                                }
                            });
                    });
                });
            }
        });
    }
}
#[test]
fn activity_preview_limit() {
    assert_eq!(activity_preview(&vec![ActivityRow::default(); 6]).len(), 5);
    let mut a = Activity::default();
    let s = crate::photo_export::Session::new();
    for i in 0..25 {
        a.select(&i.to_string())
    }
    assert_eq!(a.entries.len(), 20);
    let k = RequestKey::new(s, Some("24".into()));
    let e = &mut a.entries[0].1;
    e.views.pending = Some(k.clone());
    e.reactions.data = Some(vec![ActivityRow::default()]);
    assert!(a.finish(k, Source::Views, None));
    assert_eq!(a.entries[0].1.rows.len(), 1);
    assert!(!a.entries[0].1.empty());
}
#[test]
fn activity_sheet() {
    struct Sheet {
        start: bool,
        open: bool,
        activity: Activity,
    }
    impl App for Sheet {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            if self.start {
                self.start = false;
                ui.open_dialog(SHEET)
            }
            ui.drawer(SHEET).title(tr!("Activity")).children(|ui| {
                ui.scroll().h(200).children(|ui| {
                    ui.text(tr!("Seen"));
                });
            });
            self.open = ui.is_dialog_open(SHEET);
            self.activity.shown = true;
            self.activity.end_frame(ui);
        }
    }
    let mut app = Sheet {
        start: true,
        open: false,
        activity: Activity::default(),
    };
    app.activity.select("m");
    let s = crate::photo_export::Session::new();
    let views = RequestKey::new(s.clone(), Some("m".into()));
    let reactions = RequestKey::new(s.clone(), Some("m".into()));
    let e = &mut app.activity.entries[0].1;
    e.rows = vec![ActivityRow::default(); 6];
    e.views.pending = Some(views.clone());
    e.reactions.pending = Some(reactions.clone());
    let mut ctx = cpui::Context::new(cpui::Theme::dark());
    let mut surface = cpui::Offscreen::new(W, H, 1.).unwrap();
    assert!(
        matches!(app.activity.user_request(&s), Some(Cmd::ActivityUsers(_, ids)) if ids.len() == 5)
    );
    ctx.frame(&mut surface, &mut app);
    let Some(Cmd::ActivityUsers(lookup, ids)) = app.activity.user_request(&s) else {
        panic!()
    };
    assert_eq!(ids.len(), 6);
    ctx.input.scroll = 100.;
    ctx.frame(&mut surface, &mut app);
    assert!(app.open);
    assert!(views.active() && reactions.active());
    ctx.input.keys.push(cpui::Key::Escape);
    ctx.frame(&mut surface, &mut app);
    assert!(!app.open);
    assert!(!views.active() && !reactions.active());
    assert!(!lookup.active());
    assert!(app.activity.user_request(&s).is_none());
    assert!(!app.activity.finish(views, Source::Views, Some(vec![])));
    assert_eq!(app.activity.current.as_deref(), Some("m"));
    assert_eq!(app.activity.entries[0].1.rows.len(), 6);
    assert!(app.activity.entries[0].1.reactions.pending.is_none());
    app.start = true;
    ctx.frame(&mut surface, &mut app);
    assert!(
        matches!(app.activity.user_request(&s), Some(Cmd::ActivityUsers(key, ids)) if key.active() && ids.len() == 6)
    );
}

#[test]
fn activity_refresh_preserves_older_views() {
    let mut a = Activity::default();
    a.select("m");
    let s = crate::photo_export::Session::new();
    for ids in [vec!["a", "b"], vec!["b", "c"], vec![]] {
        let k = RequestKey::new(s.clone(), Some("m".into()));
        a.entries[0].1.views.pending = Some(k.clone());
        let rows = ids
            .into_iter()
            .map(|id| ActivityRow {
                uid: id.into(),
                viewed: true,
                ..Default::default()
            })
            .collect();
        assert!(a.finish(k, Source::Views, Some(rows)));
    }
    assert_eq!(a.entries[0].1.rows.len(), 3);
}
