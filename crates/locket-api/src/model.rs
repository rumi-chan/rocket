//! Minimal v1 models, built from either callable JSON or decoded Firestore documents.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::timestamp_ms;

fn s(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// Document id: explicit `uid` / `canonical_uid` field, else the Firestore doc id.
fn id(v: &Value, key: &str) -> Option<String> {
    s(v, key).or_else(|| s(v, "_id"))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Moment {
    pub uid: String,
    pub user: String,
    pub date_ms: i64,
    pub thumbnail_url: String,
    pub video_url: Option<String>,
    pub caption: Option<String>,
    pub group_id: Option<String>,
}

impl Moment {
    pub fn from_value(v: &Value) -> Option<Self> {
        Some(Self {
            uid: id(v, "canonical_uid")?,
            user: s(v, "user")?,
            date_ms: timestamp_ms(v.get("date")?)?,
            thumbnail_url: s(v, "thumbnail_url")?,
            video_url: s(v, "video_url"),
            caption: s(v, "caption"),
            group_id: s(v, "group_id"),
        })
    }
}

/// A document of `users/{me}/friends`. The friend's uid is the `user` field, not the doc id.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Friend {
    pub uid: String,
    /// Relationship state, not a profile field.
    pub hidden: bool,
}

impl Friend {
    pub fn from_value(v: &Value) -> Option<Self> {
        Some(Self {
            uid: s(v, "user")?,
            hidden: v.get("hidden").and_then(Value::as_bool).unwrap_or(false),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct User {
    pub uid: String,
    #[serde(default)]
    pub username: Option<String>,
    pub first_name: String,
    pub last_name: String,
    pub profile_picture_url: Option<String>,
}

impl User {
    pub fn from_value(v: &Value) -> Option<Self> {
        Some(Self {
            uid: id(v, "uid")?,
            username: s(v, "username"),
            first_name: s(v, "first_name").unwrap_or_default(),
            last_name: s(v, "last_name").unwrap_or_default(),
            profile_picture_url: s(v, "profile_picture_url"),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Conversation {
    pub uid: String,
    pub members: Vec<String>,
    pub last_body: Option<String>,
    pub last_sender: Option<String>,
    pub last_at_ms: i64,
    pub is_read: bool,
}

impl Conversation {
    pub fn from_value(v: &Value) -> Option<Self> {
        let last = v.get("latest_message").unwrap_or(&Value::Null);
        Some(Self {
            uid: id(v, "uid")?,
            members: v
                .get("members")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            last_body: s(last, "body"),
            last_sender: s(last, "sender"),
            last_at_ms: last.get("created_at").and_then(timestamp_ms).unwrap_or(0),
            is_read: v.get("is_read").and_then(Value::as_bool).unwrap_or(true),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub uid: String,
    pub body: String,
    pub sender: String,
    pub created_at_ms: i64,
    pub reply_moment: Option<String>,
    pub thumbnail_url: Option<String>,
}

impl Message {
    pub fn from_value(v: &Value) -> Option<Self> {
        Some(Self {
            uid: id(v, "uid")?,
            body: s(v, "body").unwrap_or_default(),
            sender: s(v, "sender")?,
            created_at_ms: timestamp_ms(v.get("created_at")?)?,
            reply_moment: s(v, "reply_moment"),
            thumbnail_url: s(v, "thumbnail_url"),
        })
    }
}

/// `getLatestMomentV2` result. `status == Some(304)` means nothing new since `sync_token`.
#[derive(Clone, Debug, Default)]
pub struct LatestMoment {
    pub status: Option<u16>,
    pub moments: Vec<Moment>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn friend_uid_comes_from_user_field_not_doc_id() {
        let f = Friend::from_value(&json!({"_id": "docid", "user": "u9", "hidden": true})).unwrap();
        assert_eq!(
            f,
            Friend {
                uid: "u9".into(),
                hidden: true
            }
        );
        assert!(
            !Friend::from_value(&json!({"_id": "x", "user": "u2"}))
                .unwrap()
                .hidden
        );
        assert!(Friend::from_value(&json!({"_id": "x"})).is_none());
    }

    #[test]
    fn moment_from_callable_item() {
        let m = Moment::from_value(&json!({"canonical_uid": "m1", "user": "u2",
            "date": {"_seconds": 10, "_nanoseconds": 0}, "thumbnail_url": "t", "video_url": "v"}))
        .unwrap();
        assert_eq!(m.uid, "m1");
        assert_eq!(m.user, "u2");
        assert_eq!(m.date_ms, 10_000);
        assert_eq!(m.thumbnail_url, "t");
        assert_eq!(m.video_url.as_deref(), Some("v"));
        assert_eq!(m.caption, None);
        assert_eq!(m.group_id, None);
    }

    #[test]
    fn moment_from_history_doc() {
        let m = Moment::from_value(&json!({"_id": "m1", "_name": "x/m1", "user": "u2",
            "date": "2026-12-10T00:00:00Z", "thumbnail_url": "t", "caption": "hi", "group_id": "g"}))
        .unwrap();
        assert_eq!(m.uid, "m1");
        assert_eq!(m.date_ms, 1_796_860_800_000);
        assert_eq!(m.caption.as_deref(), Some("hi"));
        assert_eq!(m.group_id.as_deref(), Some("g"));
    }

    #[test]
    fn moment_without_thumbnail_is_none() {
        assert!(
            Moment::from_value(
                &json!({"canonical_uid": "m1", "user": "u", "date": "2026-12-10T00:00:00Z"})
            )
            .is_none()
        );
    }

    #[test]
    fn conversation_and_message_from_docs() {
        let c = Conversation::from_value(&json!({"_id": "c1", "members": ["me", "u2"], "is_read": false,
            "latest_message": {"body": "yo", "sender": "u2", "created_at": "2026-12-10T00:00:00Z"}}))
        .unwrap();
        assert_eq!(c.uid, "c1");
        assert_eq!(c.members, ["me", "u2"]);
        assert_eq!(c.last_body.as_deref(), Some("yo"));
        assert_eq!(c.last_at_ms, 1_796_860_800_000);
        assert!(!c.is_read);

        let m = Message::from_value(&json!({"_id": "x1", "body": "hi", "sender": "u2",
            "created_at": "2026-12-10T00:00:00Z", "reply_moment": "m1", "thumbnail_url": "t"}))
        .unwrap();
        assert_eq!(m.uid, "x1");
        assert_eq!(m.reply_moment.as_deref(), Some("m1"));
        assert_eq!(m.created_at_ms, 1_796_860_800_000);
    }
}
