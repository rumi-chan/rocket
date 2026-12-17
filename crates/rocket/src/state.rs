//! Persisted state, which moments are shown and counted, and poll backoff.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use locket_api::{Friend, Moment, User};
use serde::{Deserialize, Serialize};

use crate::config::data_dir;

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Persisted {
    pub uid: Option<String>,
    pub sync_token: Option<String>,
    pub seen: HashSet<String>,
    pub last_seen_ms: i64,
}

impl Persisted {
    pub fn load() -> Persisted {
        std::fs::read_to_string(data_dir().join("state.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        if let Ok(s) = serde_json::to_string(self) {
            let _ = std::fs::write(data_dir().join("state.json"), s);
        }
    }
}

/// Cached indices keep the original data available for friend ordering and deletion changes.
#[derive(Default)]
pub struct MomentOrder(std::cell::OnceCell<Vec<usize>>);

pub struct MomentView<'a> {
    items: &'a [Moment],
    order: &'a [usize],
}
impl MomentOrder {
    pub fn invalidate(&mut self) {
        self.0.take();
    }
    pub fn view<'a>(&'a self, items: &'a [Moment], deleted: &HashSet<String>) -> MomentView<'a> {
        let order = self.0.get_or_init(|| {
            let mut indices: Vec<_> = (0..items.len())
                .filter(|&i| !deleted.contains(&items[i].uid))
                .collect();
            indices.sort_by_key(|&i| std::cmp::Reverse(items[i].date_ms));
            let mut seen = HashSet::new();
            indices.retain(|&i| seen.insert(items[i].uid.as_str()));
            indices
        });
        MomentView { items, order }
    }
}
impl std::ops::Index<usize> for MomentView<'_> {
    type Output = Moment;
    fn index(&self, i: usize) -> &Moment {
        &self.items[self.order[i]]
    }
}
impl<'a> MomentView<'a> {
    pub fn len(&self) -> usize {
        self.order.len()
    }
    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }
    pub fn get(&self, i: usize) -> Option<&'a Moment> {
        self.order.get(i).map(|&j| &self.items[j])
    }
    pub fn iter(&self) -> impl Iterator<Item = &'a Moment> {
        self.order.iter().map(|&i| &self.items[i])
    }
    pub fn unread(&self, me: &str, seen: &HashSet<String>) -> u32 {
        self.iter()
            .filter(|m| m.user != me && m.group_id.is_none() && !seen.contains(&m.uid))
            .count() as u32
    }
}

/// Forget seen uids that are no longer cached, so `seen` doesn't grow forever. `cached` is every
/// list the user can scroll: the feed and, while a friend filter is on, that friend's history.
pub fn prune_seen<'a>(seen: &mut HashSet<String>, cached: impl IntoIterator<Item = &'a Moment>) {
    let keep: HashSet<&str> = cached.into_iter().map(|m| m.uid.as_str()).collect();
    seen.retain(|u| keep.contains(u.as_str()));
}

/// Friend uids for the filter menu: hidden ones dropped, those with a loaded moment first (newest
/// moment first), the rest by first name (uid when the profile is not known yet).
pub fn friend_order(
    friends: &[Friend],
    moments: &[Moment],
    users: &HashMap<String, User>,
) -> Vec<String> {
    let mut latest: HashMap<&str, i64> = HashMap::new();
    for m in moments {
        let t = latest.entry(m.user.as_str()).or_insert(m.date_ms);
        *t = (*t).max(m.date_ms);
    }
    let name = |uid: &str| {
        users
            .get(uid)
            .map_or(uid, |u| u.first_name.as_str())
            .to_lowercase()
    };
    let mut seen = HashSet::new();
    let mut uids: Vec<&str> = friends
        .iter()
        .filter(|f| !f.hidden && seen.insert(f.uid.as_str()))
        .map(|f| f.uid.as_str())
        .collect();
    // Posted (Some) before not (None); newer first; then by name.
    uids.sort_by_key(|u| (std::cmp::Reverse(latest.get(u).copied()), name(u)));
    uids.into_iter().map(str::to_owned).collect()
}

#[derive(Debug)]
pub struct Backoff {
    base: Duration,
    max: Duration,
    cur: Duration,
}

impl Backoff {
    pub fn new(base: Duration, max: Duration) -> Self {
        Self {
            base,
            max,
            cur: base,
        }
    }

    /// Next wait after a failure: doubles, capped at `max`.
    pub fn fail(&mut self) -> Duration {
        self.cur = (self.cur * 2).min(self.max);
        self.cur
    }

    /// Next wait after a success: back to `base`.
    pub fn ok(&mut self) -> Duration {
        self.cur = self.base;
        self.cur
    }

    #[allow(dead_code)] // spec'd in Task 6; no caller yet
    pub fn failing(&self) -> bool {
        self.cur > self.base
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(uid: &str, user: &str, date_ms: i64, group: Option<&str>) -> Moment {
        Moment {
            uid: uid.into(),
            user: user.into(),
            date_ms,
            thumbnail_url: "t".into(),
            video_url: None,
            caption: None,
            group_id: group.map(Into::into),
        }
    }

    fn set(items: &[&str]) -> HashSet<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn fr(uid: &str, hidden: bool) -> Friend {
        Friend {
            uid: uid.into(),
            hidden,
        }
    }

    #[test]
    fn prune_keeps_filtered_uids() {
        let feed = [m("m1", "a", 10, None)];
        let filtered = [m("old", "b", 1, None)];
        let mut seen = set(&["m1", "old", "gone"]);
        prune_seen(&mut seen, feed.iter().chain(filtered.iter()));
        assert_eq!(seen, set(&["m1", "old"]));
    }

    #[test]
    fn friend_order_recent_posters_first_then_by_name_hidden_dropped() {
        let friends = [
            fr("z", false),
            fr("y", false),
            fr("x", true),
            fr("w", false),
            fr("v", false),
        ];
        let moments = [
            m("1", "y", 5, None),
            m("2", "w", 9, None),
            m("3", "y", 7, None),
            m("4", "x", 99, None),
        ];
        let users: HashMap<String, User> = [("z", "An"), ("v", "Bình")]
            .into_iter()
            .map(|(uid, name)| {
                let u = User {
                    uid: uid.into(),
                    username: None,
                    first_name: name.into(),
                    last_name: String::new(),
                    profile_picture_url: None,
                };
                (uid.to_owned(), u)
            })
            .collect();
        assert_eq!(
            friend_order(&friends, &moments, &users),
            ["w", "y", "z", "v"]
        );
    }

    #[test]
    fn friend_order_drops_duplicates() {
        let friends = [fr("a", false), fr("a", false)];
        assert_eq!(friend_order(&friends, &[], &HashMap::new()), ["a"]);
    }

    #[test]
    fn own_filter_visible_but_read() {
        let all = [m("a", "me", 1, None)];
        assert_eq!(MomentOrder::default().view(&all, &set(&[]))[0].uid, "a");
        assert_eq!(
            MomentOrder::default()
                .view(&all, &set(&[]))
                .unread("me", &set(&[])),
            0
        );
    }
    #[test]
    fn unread_skips_own_group_seen() {
        let all = [
            m("a", "me", 5, None),
            m("b", "u2", 4, Some("g")),
            m("c", "u2", 3, None),
            m("d", "u2", 2, None),
            m("e", "u3", 1, None),
        ];
        assert_eq!(
            MomentOrder::default()
                .view(&all, &set(&[]))
                .unread("me", &set(&["c"])),
            2
        );
    }

    #[test]
    fn deleted_moments_not_counted() {
        let all = [m("a", "u2", 2, None), m("b", "u2", 1, None)];
        let deleted = set(&["a"]);
        assert_eq!(
            MomentOrder::default()
                .view(&all, &deleted)
                .unread("me", &set(&[])),
            1
        );
        let order = MomentOrder::default();
        let v = order.view(&all, &deleted);
        assert!(v.iter().all(|x| x.uid != "a"));
    }

    #[test]
    fn cached_order_refreshes_when_deleted_changes() {
        let all = [
            m("a", "u", 1, None),
            m("b", "u", 2, None),
            m("a", "u", 3, None),
        ];
        let mut cache = MomentOrder::default();
        assert_eq!(cache.view(&all, &set(&[]))[0].date_ms, 3);
        cache.invalidate();
        let view = cache.view(&all, &set(&["a"]));
        assert_eq!(view.len(), 1);
        assert_eq!(view[0].uid, "b");
    }

    #[test]
    fn visible_sorted_and_deduped() {
        let all = [
            m("a", "u2", 1, None),
            m("b", "u2", 3, None),
            m("a", "u2", 1, None),
            m("c", "me", 2, None),
        ];
        let uids: Vec<_> = MomentOrder::default()
            .view(&all, &set(&[]))
            .iter()
            .map(|x| x.uid.clone())
            .collect();
        assert_eq!(uids, ["b", "c", "a"]);
    }

    #[test]
    fn prune_keeps_only_cached() {
        let mut seen = set(&["a", "gone"]);
        prune_seen(&mut seen, &[m("a", "u2", 1, None), m("b", "u2", 2, None)]);
        assert_eq!(seen, set(&["a"]));
    }

    #[test]
    fn backoff_doubles_caps_and_resets() {
        let mut b = Backoff::new(Duration::from_secs(30), Duration::from_secs(600));
        assert_eq!(b.fail(), Duration::from_secs(60));
        assert_eq!(b.fail(), Duration::from_secs(120));
        for _ in 0..10 {
            b.fail();
        }
        assert_eq!(b.fail(), Duration::from_secs(600));
        assert!(b.failing());
        assert_eq!(b.ok(), Duration::from_secs(30));
        assert!(!b.failing());
    }
}
