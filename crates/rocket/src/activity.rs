#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Views,
    Reactions,
}
use crate::photo_export::Session;
use locket_api::{Cursor, Moment, timestamp_ms};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Clone)]
pub struct RequestKey {
    pub session: Session,
    pub moment: Option<String>,
    ticket: Session,
}
impl RequestKey {
    pub fn new(session: Session, moment: Option<String>) -> Self {
        Self {
            session,
            moment,
            ticket: Session::new(),
        }
    }
    pub fn accepts(&self, k: &Self) -> bool {
        self.session.same(&k.session)
            && self.moment == k.moment
            && self.ticket.same(&k.ticket)
            && self.active()
    }
    pub fn active(&self) -> bool {
        self.session.is_active() && self.ticket.is_active()
    }
    pub fn cancel(&self) {
        self.ticket.cancel()
    }
}
#[derive(Default)]
pub struct Pages {
    pub items: Vec<Moment>,
    pub next: Option<Cursor>,
    seen: Vec<Cursor>,
}
impl Pages {
    pub fn append(&mut self, page: Vec<Moment>, next: Option<Cursor>) {
        self.next = next.filter(|c| !self.seen.contains(c));
        if let Some(c) = &self.next {
            self.seen.push(c.clone())
        }
        let mut ids: std::collections::HashSet<_> =
            self.items.iter().map(|m| m.uid.clone()).collect();
        self.items
            .extend(page.into_iter().filter(|m| ids.insert(m.uid.clone())));
    }
}

#[derive(Clone, Default)]
pub struct ActivityRow {
    pub uid: String,
    pub viewed: bool,
    pub viewed_ms: Option<i64>,
    pub emoji: Option<String>,
    pub reacted_ms: Option<i64>,
}
fn field(v: &Value, k: &str) -> Option<String> {
    Some(v[k].as_str().filter(|s| !s.is_empty())?.to_owned())
}
pub fn parse_views(v: &Value) -> Option<Vec<ActivityRow>> {
    v.pointer("/data/moment_views")?
        .as_array()?
        .iter()
        .map(|v| {
            Some(ActivityRow {
                uid: field(v, "user")?,
                viewed: true,
                viewed_ms: timestamp_ms(&v["viewed_at"]),
                ..Default::default()
            })
        })
        .collect()
}
pub fn parse_reactions(docs: &[Value]) -> Option<Vec<ActivityRow>> {
    docs.iter()
        .map(|v| {
            Some(ActivityRow {
                uid: field(v, "user")?,
                emoji: Some(field(v, "string")?),
                reacted_ms: timestamp_ms(&v["created_at"]),
                ..Default::default()
            })
        })
        .collect()
}
pub fn merge_activity(views: &[ActivityRow], reacts: &[ActivityRow]) -> Vec<ActivityRow> {
    let mut indexes = HashMap::new();
    let mut rows = Vec::<ActivityRow>::new();
    // Without comparable times, preserve the first reaction in source order.
    let unknown: std::collections::HashSet<_> = reacts
        .iter()
        .filter(|r| r.reacted_ms.is_none())
        .map(|r| &r.uid)
        .collect();
    for r in views.iter().chain(reacts) {
        let i = *indexes.entry(&r.uid).or_insert_with(|| {
            rows.push(ActivityRow {
                uid: r.uid.clone(),
                ..Default::default()
            });
            rows.len() - 1
        });
        let row = &mut rows[i];
        row.viewed |= r.viewed;
        row.viewed_ms = row.viewed_ms.max(r.viewed_ms);
        if r.emoji.is_some()
            && (row.emoji.is_none() || (!unknown.contains(&r.uid) && r.reacted_ms > row.reacted_ms))
        {
            row.emoji = r.emoji.clone();
            if !unknown.contains(&r.uid) {
                row.reacted_ms = r.reacted_ms
            }
        }
    }
    rows.sort_by_key(|r| std::cmp::Reverse(r.viewed_ms.max(r.reacted_ms)));
    rows
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn p2_merge() {
        let views =
            parse_views(&json!({"data":{"moment_views":[{"user":"a"},{"user":"a"}]}})).unwrap();
        let reacts = parse_reactions(&[
            json!({"user":"b","string":"1"}),
            json!({"user":"b","string":"2","created_at":"2026-12-10T00:00:00Z"}),
        ])
        .unwrap();
        let rows = merge_activity(&views, &reacts);
        assert_eq!(rows.len(), 2);
        assert!(rows[0].viewed);
        assert!(!rows[1].viewed);
        assert_eq!(rows[1].emoji.as_deref(), Some("1"));
        assert!(parse_views(&json!({})).is_none());
    }
    #[test]
    fn p2_stale() {
        let a = RequestKey::new(Session::new(), Some("a".into()));
        let b = RequestKey::new(Session::new(), Some("a".into()));
        assert!(!a.accepts(&b));
        assert!(a.accepts(&a.clone()));
        a.session.cancel();
        assert!(!a.accepts(&a));
    }
    #[test]
    fn p2_pages() {
        let mut p = Pages::default();
        let c = Cursor {
            doc_name: "m".into(),
            date_rfc3339: "d".into(),
        };
        p.append(vec![], Some(c.clone()));
        assert_eq!(p.next, Some(c.clone()));
        p.append(vec![], Some(c));
        assert!(p.next.is_none());
    }
}
