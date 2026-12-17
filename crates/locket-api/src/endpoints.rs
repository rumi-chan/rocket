//! The v1 calls. Payload shapes come from static analysis of the official clients.

use serde_json::{Value, json};

use crate::{
    Client, Conversation, Cursor, Error, Friend, LatestMoment, Message, Moment, Result, User,
    ordered_query,
};

const HISTORY_PAGE: u32 = 24;

/// Items of a list response: a bare array or `{data: [..]}`.
fn items(v: &Value) -> &[Value] {
    v.as_array()
        .or_else(|| v.get("data").and_then(Value::as_array))
        .map_or(&[], Vec::as_slice)
}

impl Client {
    fn uid(&self) -> Result<String> {
        self.session().map(|s| s.uid).ok_or(Error::SessionExpired)
    }

    pub async fn latest_moment(&self, sync_token: Option<&str>) -> Result<LatestMoment> {
        let mut req = json!({"should_count_missed_moments": true, "last_fetch": 1, "include_group_moments": false});
        if let Some(t) = sync_token {
            req["sync_token"] = t.into();
        }
        let v: Value = self.call("getLatestMomentV2", &req).await?;
        Ok(LatestMoment {
            status: v.get("status").and_then(Value::as_u64).map(|s| s as u16),
            moments: items(&v).iter().filter_map(Moment::from_value).collect(),
        })
    }

    /// One page of `history/{uid}/entries`, newest first. The cursor is `None` on the last page.
    /// `author` keeps only that user's moments: still my own history, never `history/{author}`.
    pub async fn history_page(
        &self,
        after: Option<&Cursor>,
        author: Option<&str>,
    ) -> Result<(Vec<Moment>, Option<Cursor>)> {
        let parent = format!("history/{}", self.uid()?);
        let docs = self
            .run_query(
                "locket",
                &parent,
                ordered_query(
                    "entries",
                    "date",
                    HISTORY_PAGE,
                    after,
                    author.map(|a| ("user", a)),
                ),
            )
            .await?;
        let cursor = (docs.len() == HISTORY_PAGE as usize)
            .then(|| docs.last())
            .flatten()
            .and_then(|d| {
                Some(Cursor {
                    date_rfc3339: d["date"].as_str()?.to_owned(),
                    doc_name: d["_name"].as_str()?.to_owned(),
                })
            });
        Ok((docs.iter().filter_map(Moment::from_value).collect(), cursor))
    }

    /// `users/{uid}/friends`. Includes hidden friends; the caller decides what to show.
    pub async fn friends(&self) -> Result<Vec<Friend>> {
        let parent = format!("users/{}", self.uid()?);
        let q = json!({"structuredQuery": {"from": [{"collectionId": "friends"}]}});
        let docs = self.run_query("(default)", &parent, q).await?;
        Ok(docs.iter().filter_map(Friend::from_value).collect())
    }

    /// Android 1.247.3 subscribes to the current user's incoming_friend_requests.
    pub async fn incoming_requests(&self) -> Result<Vec<String>> {
        let parent = format!("users/{}", self.uid()?);
        let q = json!({"structuredQuery":{"from":[{"collectionId":"incoming_friend_requests"}]}});
        let docs = self.run_query("(default)", &parent, q).await?;
        Ok(docs
            .iter()
            .filter_map(|v| {
                ["user", "uid", "_id"]
                    .iter()
                    .find_map(|k| v[*k].as_str().filter(|s| !s.is_empty()).map(str::to_owned))
            })
            .collect())
    }

    pub async fn deleted_moment_ids(&self) -> Result<Vec<String>> {
        let parent = format!("users/{}", self.uid()?);
        let docs = self
            .run_query(
                "(default)",
                &parent,
                ordered_query("deleted_moments", "date", 500, None, None),
            )
            .await?;
        Ok(docs
            .iter()
            .filter_map(|d| d["moment_uid"].as_str().map(str::to_owned))
            .collect())
    }

    pub async fn conversations(&self) -> Result<Vec<Conversation>> {
        let parent = format!("users/{}", self.uid()?);
        let q = ordered_query("conversations", "latest_message.created_at", 50, None, None);
        let docs = self.run_query("(default)", &parent, q).await?;
        Ok(docs.iter().filter_map(Conversation::from_value).collect())
    }

    /// Latest 50 messages, newest first.
    pub async fn messages(&self, conversation_uid: &str) -> Result<Vec<Message>> {
        let parent = format!("conversations/{conversation_uid}");
        let docs = self
            .run_query(
                "(default)",
                &parent,
                ordered_query("messages", "created_at", 50, None, None),
            )
            .await?;
        Ok(docs.iter().filter_map(Message::from_value).collect())
    }

    pub async fn fetch_users(&self, uids: &[String]) -> Result<Vec<User>> {
        let v: Value = self.call("fetchUsers", &json!({"user_uids": uids})).await?;
        Ok(items(&v).iter().filter_map(User::from_value).collect())
    }

    /// `reaction` is the emoji itself; `intensity: 0` checked against the phone app (api-notes).
    pub async fn react(&self, m: &Moment, emoji: &str) -> Result<()> {
        let req =
            json!({"moment_uid": m.uid, "owner_uid": m.user, "reaction": emoji, "intensity": 0});
        self.call::<_, Value>("reactToMoment", &req).await.map(drop)
    }

    pub async fn mark_viewed(&self, moment_uid: &str) -> Result<()> {
        self.call::<_, Value>("markMomentAsViewed", &json!({"moment_uid": moment_uid}))
            .await
            .map(drop)
    }

    pub async fn send_message(
        &self,
        receiver_uid: &str,
        text: &str,
        moment_uid: Option<&str>,
    ) -> Result<()> {
        let req = json!({"msg": text, "receiver_uid": receiver_uid, "moment_uid": moment_uid,
            "client_token": uuid::Uuid::new_v4().to_string()});
        self.call::<_, Value>("sendChatMessageV2", &req)
            .await
            .map(drop)
    }

    pub async fn mark_read(&self, conversation_uid: &str) -> Result<()> {
        self.call::<_, Value>("markAsRead", &json!({"conversation_uid": conversation_uid}))
            .await
            .map(drop)
    }
}
