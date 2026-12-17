//! Snapshot-only sources. Keep the last successful baseline across transient failures.
use super::*;
use std::collections::HashMap;

pub(super) struct Social {
    targets: tokio::sync::watch::Sender<Vec<String>>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Social {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Social {
    pub fn start(client: Client, out: Out, key: RequestKey) -> Self {
        let (targets, mut rx) = tokio::sync::watch::channel(Vec::<String>::new());
        let task = tokio::spawn(async move {
            let mut invites = None;
            let mut reactions = HashMap::new();
            let mut tick = tokio::time::interval(Duration::from_secs(60));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                let scheduled = tokio::select! {
                    _=tick.tick()=>true,
                    result=rx.changed()=>{if result.is_err(){break;}false},
                };
                if !key.active() {
                    break;
                }
                let ids = rx.borrow_and_update().clone();
                reactions.retain(|id, _| ids.contains(id));
                if scheduled
                    && let Ok(Ok(rows)) =
                        tokio::time::timeout(Duration::from_secs(10), client.incoming_requests())
                            .await
                {
                    for sender in changes(&mut invites, rows) {
                        out.send(Event::Social(key.clone(), sender, None));
                    }
                }
                for id in ids {
                    if !scheduled && reactions.contains_key(&id) {
                        continue;
                    }
                    if let Ok(Ok(docs)) =
                        tokio::time::timeout(Duration::from_secs(10), client.moment_reactions(&id))
                            .await
                        && let Some(rows) = crate::activity::parse_reactions(&docs)
                    {
                        let snapshot = rows
                            .into_iter()
                            .map(|r| (r.uid, r.emoji.unwrap_or_default(), r.reacted_ms))
                            .collect();
                        for (sender, emoji, _) in
                            changes(reactions.entry(id.clone()).or_default(), snapshot)
                        {
                            out.send(Event::Social(
                                key.clone(),
                                sender,
                                Some((id.clone(), emoji)),
                            ));
                        }
                    }
                }
            }
        });
        Self { targets, task }
    }

    pub fn update(&self, items: &[Moment], me: &str, deleted: &HashSet<String>) {
        let ids = items
            .iter()
            .filter(|m| m.user == me && m.group_id.is_none() && !deleted.contains(&m.uid))
            .take(3)
            .map(|m| m.uid.clone())
            .collect::<Vec<_>>();
        self.set(ids);
    }
    pub fn set(&self, ids: Vec<String>) {
        self.targets.send_if_modified(|current| {
            if *current == ids {
                return false;
            }
            *current = ids;
            true
        });
    }
}
fn changes<T: Eq + std::hash::Hash + Clone>(old: &mut Option<HashSet<T>>, rows: Vec<T>) -> Vec<T> {
    let snapshot = rows.into_iter().collect::<HashSet<_>>();
    let new = old
        .as_ref()
        .map(|prev| snapshot.difference(prev).take(5).cloned().collect())
        .unwrap_or_default();
    *old = Some(snapshot);
    new
}

#[test]
fn silent_baseline_and_idempotent_refresh() {
    let mut prev = None;
    assert!(changes(&mut prev, vec![1, 2]).is_empty());
    assert_eq!(changes(&mut prev, vec![1, 3, 3]), vec![3]);
    assert!(changes(&mut prev, vec![3, 1]).is_empty());
    assert!(changes(&mut prev, vec![3]).is_empty());
}

#[tokio::test]
async fn reply_and_friend_requests_use_local_session_only() {
    use serde_json::json;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{body_partial_json, path},
    };
    let server = MockServer::start().await;
    Mock::given(path("/sendChatMessageV2"))
        .and(body_partial_json(
            json!({"data":{"receiver_uid":"friend","msg":"ok","moment_uid":null}}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"result":{}})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(path("/projects/test/databases/(default)/documents/users/me:runQuery"))
        .and(body_partial_json(json!({"structuredQuery":{"from":[{"collectionId":"incoming_friend_requests"}]}})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{"document":{"name":"users/me/incoming_friend_requests/doc","fields":{"user":{"stringValue":"friend"}}}}]))).expect(1).mount(&server).await;
    let (tx, rx) = mpsc::channel();
    let mut w = Worker::new(
        Config::default(),
        Out {
            tx,
            wake: Arc::new(|| {}),
        },
        reqwest::Client::new(),
    );
    let mut api = ApiConfig::new("test", "test");
    api.functions_base = server.uri();
    api.firestore_base = server.uri();
    w.client = Client::new(api);
    w.client.set_session(locket_api::Session {
        uid: "me".into(),
        id_token: "test".into(),
        refresh_token: String::new(),
        expires_at_ms: i64::MAX,
    });
    assert_eq!(w.client.incoming_requests().await.unwrap(), ["friend"]);
    let key = RequestKey::new(w.exports.clone(), None);
    w.handle(Cmd::QuickReply(key.clone(), "friend".into(), "ok".into()))
        .await;
    assert!(rx.try_recv().is_err());
    key.cancel();
    w.handle(Cmd::QuickReply(key, "friend".into(), "ok".into()))
        .await;
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}
