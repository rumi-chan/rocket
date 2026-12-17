//! A bounded Firestore target with an independent checkpoint per subscription.
//! The worker still owns pagination, REST refresh, local state and UI events.
use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use googleapis_tonic_google_firestore_v1::google::firestore::v1::{
    Document, ListenRequest, ListenResponse, StructuredQuery, Target, Value,
    firestore_client::FirestoreClient,
    listen_request::TargetChange::AddTarget,
    listen_response::ResponseType as Response,
    structured_query::{CollectionSelector, Direction, FieldReference, Order},
    target::{QueryTarget, ResumeType, TargetType, query_target::QueryType},
    target_change::TargetChangeType as Change,
    value::ValueType,
};
use locket_api::{Client, Conversation, Message, Session};
use tokio::{
    sync::mpsc,
    task::JoinHandle,
    time::{sleep, timeout},
};
use tokio_stream::wrappers::ReceiverStream;
use tonic::{
    Code, Request, Streaming,
    transport::{ClientTlsConfig, Endpoint},
};

const TARGET: i32 = 2;
const SETUP: Duration = Duration::from_secs(20);
const IDLE: Duration = Duration::from_secs(120);

#[derive(Default, Clone)]
pub(super) enum Topic {
    #[default]
    Feed,
    Conversations,
    Messages(String),
}

struct Spec {
    database: String,
    topic: Topic,
}

impl Spec {
    fn new(project: &str, topic: Topic) -> Self {
        let name = if matches!(topic, Topic::Feed) {
            "locket"
        } else {
            "(default)"
        };
        Self {
            database: format!("projects/{project}/databases/{name}"),
            topic,
        }
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Signal {
    Current(Option<String>),
    Changed,
    Conversations(Vec<Conversation>),
    Messages(Vec<Message>),
    Offline,
}

pub(super) struct Listener {
    task: JoinHandle<()>,
    rx: mpsc::Receiver<Signal>,
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Listener {
    pub fn start(client: Client, project: &str, uid: String, topic: Topic) -> Self {
        let (tx, rx) = mpsc::channel(8);
        let task = tokio::spawn(supervise(
            client,
            Spec::new(project, topic),
            uid,
            tx,
            listen,
        ));
        Self { task, rx }
    }

    pub async fn next(&mut self) -> Option<Signal> {
        self.rx.recv().await
    }
}

fn request(spec: &Spec, uid: &str, token: &[u8]) -> ListenRequest {
    let db = &spec.database;
    let (parent, collection, order, limit) = match &spec.topic {
        Topic::Feed => (format!("history/{uid}"), "entries", "date", 1),
        Topic::Conversations => (
            format!("users/{uid}"),
            "conversations",
            "latest_message.created_at",
            50,
        ),
        Topic::Messages(id) => (format!("conversations/{id}"), "messages", "created_at", 50),
    };
    let query = StructuredQuery {
        from: vec![CollectionSelector {
            collection_id: collection.into(),
            all_descendants: false,
        }],
        order_by: vec![Order {
            field: Some(FieldReference {
                field_path: order.into(),
            }),
            direction: Direction::Descending.into(),
        }],
        limit: Some(limit),
        ..Default::default()
    };
    ListenRequest {
        database: db.into(),
        target_change: Some(AddTarget(Target {
            target_id: TARGET,
            target_type: Some(TargetType::Query(QueryTarget {
                parent: format!("{db}/documents/{parent}"),
                query_type: Some(QueryType::StructuredQuery(query)),
            })),
            resume_type: (!token.is_empty()).then(|| ResumeType::ResumeToken(token.to_vec())),
            ..Default::default()
        })),
        ..Default::default()
    }
}

struct Stream {
    // Keep the client side of the bidirectional RPC open.
    _sender: mpsc::Sender<ListenRequest>,
    responses: Streaming<ListenResponse>,
}

async fn connect(spec: &Spec, session: &Session, token: &[u8]) -> Result<Stream, Code> {
    let channel = Endpoint::from_static("https://firestore.googleapis.com")
        .tls_config(ClientTlsConfig::new().with_webpki_roots())
        .map_err(|_| Code::Internal)?
        .connect()
        .await
        .map_err(|_| Code::Unavailable)?;
    let (tx, rx) = mpsc::channel(1);
    tx.send(request(spec, &session.uid, token))
        .await
        .map_err(|_| Code::Cancelled)?;
    let mut req = Request::new(ReceiverStream::new(rx));
    let mut auth = format!("Bearer {}", session.id_token)
        .parse::<tonic::metadata::AsciiMetadataValue>()
        .map_err(|_| Code::Unauthenticated)?;
    auth.set_sensitive(true);
    req.metadata_mut().insert("authorization", auth);
    req.metadata_mut().insert(
        "google-cloud-resource-prefix",
        spec.database.parse().map_err(|_| Code::InvalidArgument)?,
    );
    let responses = FirestoreClient::new(channel)
        .listen(req)
        .await
        .map_err(|s| s.code())?
        .into_inner();
    Ok(Stream {
        _sender: tx,
        responses,
    })
}

// The query window and token are a pair. Discard uncommitted changes on disconnect.
#[derive(Default, Clone)]
struct Checkpoint {
    token: Vec<u8>,
    docs: BTreeMap<String, Arc<serde_json::Value>>,
}

#[derive(Default)]
struct Attempt {
    topic: Topic,
    pending: Checkpoint,
    current: bool,
    dirty: bool,
}

impl Attempt {
    fn snapshot(&self, initial: bool) -> Result<Signal, Code> {
        let docs = &self.pending.docs;
        if matches!(self.topic, Topic::Feed) {
            if docs.len() > 1 {
                return Err(Code::DataLoss);
            }
            if !initial {
                return Ok(Signal::Changed);
            }
            let head = docs.values().next().and_then(|row| {
                row["canonical_uid"]
                    .as_str()
                    .or_else(|| row["_id"].as_str())
                    .map(str::to_owned)
            });
            return Ok(Signal::Current(head));
        }
        if docs.len() > 50 {
            return Err(Code::DataLoss);
        }
        // Firestore implicitly breaks timestamp ties by document path DESC.
        let mut rows: Vec<_> = docs.values().rev().map(Arc::as_ref).collect();
        let conversations = matches!(self.topic, Topic::Conversations);
        rows.sort_by_key(|r| {
            let date = if conversations {
                &r["latest_message"]["created_at"]
            } else {
                &r["created_at"]
            };
            std::cmp::Reverse((date["seconds"].as_i64(), date["nanoseconds"].as_i64()))
        });
        if conversations {
            Ok(Signal::Conversations(
                rows.into_iter()
                    .filter_map(Conversation::from_value)
                    .collect(),
            ))
        } else {
            Ok(Signal::Messages(
                rows.into_iter().filter_map(Message::from_value).collect(),
            ))
        }
    }

    fn apply(&mut self, response: Response) -> Result<Option<Signal>, Code> {
        match response {
            Response::DocumentChange(c) => {
                let doc = c.document.ok_or(Code::DataLoss)?;
                if c.removed_target_ids.contains(&TARGET) && !c.target_ids.contains(&TARGET) {
                    self.remove(&doc.name);
                    return Ok(None);
                }
                let row = decode(&doc, &self.topic);
                if matches!(self.topic, Topic::Feed)
                    || self
                        .pending
                        .docs
                        .get(&doc.name)
                        .is_none_or(|old| **old != row)
                {
                    self.pending.docs.insert(doc.name, Arc::new(row));
                    self.dirty = true;
                }
            }
            Response::DocumentRemove(c) => self.remove(&c.document),
            Response::DocumentDelete(c) => self.remove(&c.document),
            Response::Filter(f) => {
                if f.count != self.pending.docs.len() as i32 {
                    return Err(Code::FailedPrecondition);
                }
            }
            Response::TargetChange(c) => {
                if let Some(cause) = c.cause {
                    return Err(Code::from_i32(cause.code));
                }
                match c.target_change_type() {
                    Change::Reset | Change::Remove => return Err(Code::FailedPrecondition),
                    Change::Add => return Ok(None),
                    Change::Current | Change::NoChange => {}
                }
                if !c.resume_token.is_empty() {
                    self.pending.token = c.resume_token;
                }
                if !self.current && c.target_change_type == Change::Current as i32 {
                    self.current = true;
                    self.dirty = false;
                    return self.snapshot(true).map(Some);
                }
                if self.current && std::mem::take(&mut self.dirty) {
                    return self.snapshot(false).map(Some);
                }
            }
        }
        Ok(None)
    }

    fn remove(&mut self, name: &str) {
        self.dirty |= self.pending.docs.remove(name).is_some();
    }
}

// Only decode changed rows. Retain the fields the existing model parsers use.
fn decode(doc: &Document, topic: &Topic) -> serde_json::Value {
    let keys: &[&str] = match topic {
        Topic::Feed => &["canonical_uid"],
        Topic::Conversations => &["uid", "members", "is_read", "latest_message"],
        Topic::Messages(_) => &[
            "uid",
            "body",
            "sender",
            "created_at",
            "reply_moment",
            "thumbnail_url",
        ],
    };
    let mut row = serde_json::json!({"_id":doc.name.rsplit('/').next().unwrap_or_default()});
    for &key in keys {
        if let Some(field) = doc.fields.get(key) {
            row[key] = plain(field);
        }
    }
    row
}

// Match the SDK-shaped JSON accepted by the shared REST model parsers.
fn plain(value: &Value) -> serde_json::Value {
    use serde_json::{Value as Json, json};
    match &value.value_type {
        Some(ValueType::StringValue(s)) => Json::from(s.as_str()),
        Some(ValueType::BooleanValue(b)) => Json::from(*b),
        Some(ValueType::TimestampValue(t)) => json!({"seconds":t.seconds,"nanoseconds":t.nanos}),
        Some(ValueType::MapValue(m)) => Json::Object(
            m.fields
                .iter()
                .map(|(k, v)| (k.clone(), plain(v)))
                .collect(),
        ),
        Some(ValueType::ArrayValue(a)) => Json::Array(a.values.iter().map(plain).collect()),
        _ => Json::Null,
    }
}

impl Stream {
    async fn receive(
        &mut self,
        attempt: &mut Attempt,
        saved: &mut Checkpoint,
    ) -> Result<Option<Signal>, Code> {
        let response = self
            .responses
            .message()
            .await
            .map_err(|s| s.code())?
            .ok_or(Code::Unavailable)?
            .response_type
            .ok_or(Code::DataLoss)?;
        let checkpoint =
            matches!(&response, Response::TargetChange(c) if !c.resume_token.is_empty());
        let signal = attempt.apply(response)?;
        if checkpoint && attempt.current {
            *saved = attempt.pending.clone();
        }
        Ok(signal)
    }
}

fn fresh(session: &Session) -> bool {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    !session.id_token.is_empty() && !session.needs_refresh(now.as_millis() as i64)
}

async fn listen(
    spec: &Spec,
    session: &Session,
    saved: &mut Checkpoint,
    tx: &mpsc::Sender<Signal>,
    retry: &mut u64,
) -> Result<(), Code> {
    let mut stream = timeout(SETUP, connect(spec, session, &saved.token))
        .await
        .map_err(|_| Code::DeadlineExceeded)??;
    let mut attempt = Attempt {
        topic: spec.topic.clone(),
        pending: saved.clone(),
        ..Default::default()
    };
    let setup_deadline = tokio::time::Instant::now() + SETUP;
    while fresh(session) {
        let deadline = if attempt.current {
            tokio::time::Instant::now() + IDLE
        } else {
            setup_deadline
        };
        if let Some(signal) = tokio::time::timeout_at(deadline, stream.receive(&mut attempt, saved))
            .await
            .map_err(|_| Code::DeadlineExceeded)??
        {
            *retry = 1;
            tx.send(signal).await.map_err(|_| Code::Cancelled)?;
        }
    }
    Err(Code::Unauthenticated)
}

async fn supervise(
    client: Client,
    spec: Spec,
    uid: String,
    tx: mpsc::Sender<Signal>,
    mut attempt: impl AsyncFnMut(
        &Spec,
        &Session,
        &mut Checkpoint,
        &mpsc::Sender<Signal>,
        &mut u64,
    ) -> Result<(), Code>,
) {
    let mut saved = Checkpoint::default();
    let mut retry = 1;
    while let Some(session) = client.session().filter(|s| s.uid == uid) {
        // REST owns refresh and persists rotated credentials. On restore the first
        // REST fetch will populate the empty ID token.
        if !fresh(&session) {
            sleep(Duration::from_secs(1)).await;
            continue;
        }
        let result = attempt(&spec, &session, &mut saved, &tx, &mut retry).await;
        if matches!(
            result,
            Err(Code::FailedPrecondition
                | Code::InvalidArgument
                | Code::OutOfRange
                | Code::DataLoss
                | Code::NotFound)
        ) {
            saved = Checkpoint::default();
        }
        if tx.send(Signal::Offline).await.is_err() {
            return;
        }
        sleep(Duration::from_secs(retry)).await;
        retry = (retry * 2).min(60);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googleapis_tonic_google_firestore_v1::google::firestore::v1::{
        Document, DocumentChange, DocumentRemove, TargetChange,
    };

    fn change(kind: Change) -> Response {
        Response::TargetChange(TargetChange {
            target_change_type: kind.into(),
            ..Default::default()
        })
    }

    fn document(name: &str) -> Response {
        Response::DocumentChange(DocumentChange {
            document: Some(Document {
                name: name.into(),
                ..Default::default()
            }),
            target_ids: vec![TARGET],
            ..Default::default()
        })
    }

    #[test]
    fn thread_replays_deltas_without_duplication_and_orders_timestamp_ties() {
        fn msg(id: &str, nanos: i32, body: &str) -> Response {
            let mut created = ValueType::TimestampValue(Default::default());
            if let ValueType::TimestampValue(t) = &mut created {
                t.seconds = 12;
                t.nanos = nanos;
            }
            let mut c = document(id);
            if let Response::DocumentChange(ref mut change) = c {
                let doc = change.document.as_mut().unwrap();
                for (key, v) in [
                    ("sender", ValueType::StringValue("sender".into())),
                    ("body", ValueType::StringValue(body.into())),
                    ("created_at", created),
                ] {
                    doc.fields.insert(
                        key.into(),
                        Value {
                            value_type: Some(v),
                        },
                    );
                }
            }
            c
        }
        let mut a = Attempt {
            topic: Topic::Messages("test".into()),
            ..Default::default()
        };
        a.apply(msg("a", 5, "original")).unwrap();
        a.apply(msg("b", 5, "second")).unwrap();
        let Some(Signal::Messages(items)) = a.apply(change(Change::Current)).unwrap() else {
            panic!()
        };
        assert_eq!(items[0].uid, "b");
        a.apply(msg("b", 5, "second")).unwrap();
        assert_eq!(a.apply(change(Change::NoChange)), Ok(None));
        a.apply(msg("a", 5, "edited")).unwrap();
        a.apply(msg("0", 6, "newest")).unwrap();
        a.apply(Response::DocumentDelete(
            googleapis_tonic_google_firestore_v1::google::firestore::v1::DocumentDelete {
                document: "b".into(),
                ..Default::default()
            },
        ))
        .unwrap();
        let Some(Signal::Messages(items)) = a.apply(change(Change::NoChange)).unwrap() else {
            panic!()
        };
        assert_eq!(
            items.iter().map(|m| m.body.as_str()).collect::<Vec<_>>(),
            ["newest", "edited"]
        );
        let mut resumed = Attempt {
            topic: a.topic,
            pending: a.pending,
            ..Default::default()
        };
        assert_eq!(
            resumed.apply(change(Change::Current)),
            Ok(Some(Signal::Messages(items)))
        );
    }

    #[test]
    fn inbox_read_receipt_and_removal_update_the_same_row() {
        let mut a = Attempt {
            topic: Topic::Conversations,
            ..Default::default()
        };
        let mut c = document("c");
        if let Response::DocumentChange(ref mut change) = c {
            change.document.as_mut().unwrap().fields.insert(
                "is_read".into(),
                Value {
                    value_type: Some(ValueType::BooleanValue(false)),
                },
            );
        }
        a.apply(c).unwrap();
        let Some(Signal::Conversations(items)) = a.apply(change(Change::Current)).unwrap() else {
            panic!()
        };
        assert!(!items[0].is_read);
        a.apply(document("c")).unwrap();
        let Some(Signal::Conversations(items)) = a.apply(change(Change::NoChange)).unwrap() else {
            panic!()
        };
        assert_eq!(items.len(), 1);
        assert!(items[0].is_read);
        a.apply(Response::DocumentRemove(DocumentRemove {
            document: "c".into(),
            ..Default::default()
        }))
        .unwrap();
        assert_eq!(
            a.apply(change(Change::NoChange)),
            Ok(Some(Signal::Conversations(vec![])))
        );
    }

    #[test]
    fn changes_are_batched_and_heartbeats_are_silent() {
        let mut a = Attempt::default();
        assert_eq!(a.apply(document("path/a")), Ok(None));
        assert_eq!(
            a.apply(change(Change::Current)),
            Ok(Some(Signal::Current(Some("a".into()))))
        );
        assert_eq!(a.apply(change(Change::NoChange)), Ok(None));
        a.apply(document("path/b")).unwrap();
        a.apply(Response::DocumentRemove(DocumentRemove {
            document: "path/a".into(),
            ..Default::default()
        }))
        .unwrap();
        assert_eq!(a.apply(change(Change::NoChange)), Ok(Some(Signal::Changed)));
        assert!(a.pending.docs.contains_key("path/b"));
        assert_eq!(a.apply(change(Change::NoChange)), Ok(None));
    }

    #[test]
    fn bounded_query_resumes_only_with_checkpoint() {
        for token in [vec![], vec![1, 2, 3]] {
            let Some(AddTarget(t)) =
                request(&Spec::new("test", Topic::Feed), "owner", &token).target_change
            else {
                panic!()
            };
            assert_eq!(
                t.resume_type,
                (!token.is_empty()).then_some(ResumeType::ResumeToken(token))
            );
            let Some(TargetType::Query(q)) = t.target_type else {
                panic!()
            };
            assert_eq!(
                q.parent,
                "projects/test/databases/locket/documents/history/owner"
            );
            let Some(QueryType::StructuredQuery(q)) = q.query_type else {
                panic!()
            };
            assert_eq!(q.limit, Some(1));
            assert_eq!(q.from[0].collection_id, "entries");
            assert_eq!(q.order_by[0].direction(), Direction::Descending);
        }
    }

    #[tokio::test]
    async fn reconnect_preserves_checkpoint_until_rejected() {
        let client = Client::new(locket_api::ApiConfig::new("test", "project"));
        client.set_session(Session {
            uid: "user".into(),
            id_token: "test".into(),
            refresh_token: String::new(),
            expires_at_ms: i64::MAX,
        });
        let (tx, mut rx) = mpsc::channel(8);
        tokio::time::pause();
        let start = tokio::time::Instant::now();
        let mut calls = 0;
        supervise(
            client.clone(),
            Spec::new("project", Topic::Feed),
            "user".into(),
            tx,
            async |_, _, saved, tx, _| {
                calls += 1;
                match calls {
                    1 => {
                        saved.token = vec![42];
                        tx.send(Signal::Current(None)).await.unwrap();
                        Err(Code::Unavailable)
                    }
                    2 => {
                        assert_eq!(start.elapsed().as_secs(), 1);
                        assert_eq!(saved.token, [42]);
                        Err(Code::InvalidArgument)
                    }
                    3 => {
                        assert_eq!(start.elapsed().as_secs(), 3);
                        assert!(saved.token.is_empty());
                        client.sign_out();
                        Err(Code::Cancelled)
                    }
                    _ => panic!("retried after logout"),
                }
            },
        )
        .await;
        assert_eq!(calls, 3);
        assert_eq!(rx.recv().await, Some(Signal::Current(None)));
        assert_eq!(rx.recv().await, Some(Signal::Offline));
    }

    fn account() -> (Client, String, String) {
        use crate::{
            config::{Config, data_dir},
            secrets,
            state::Persisted,
        };
        let cfg: Config = toml::from_str(
            &std::fs::read_to_string(data_dir().join("config.toml")).expect("config"),
        )
        .map_err(|_| ())
        .expect("config format");
        let uid = Persisted::load().uid.expect("signed in");
        let mut api = locket_api::ApiConfig::new(cfg.api_key, &cfg.project_id);
        api.ios_bundle_id = (!cfg.ios_bundle_id.is_empty()).then_some(cfg.ios_bundle_id);
        let client = Client::new(api);
        client.restore(
            uid.clone(),
            secrets::load_refresh(&uid).expect("Rocket session"),
        );
        (client, cfg.project_id, uid)
    }

    #[tokio::test]
    #[ignore = "real signed-in Rocket account, reads Feed and refreshes session"]
    async fn live_resume() {
        let (client, project, uid) = account();
        let (page, _) = client
            .history_page(None, None)
            .await
            .map_err(|_| ())
            .expect("REST feed");
        verify_resume(
            client,
            &project,
            uid,
            Topic::Feed,
            Signal::Current(page.first().map(|m| m.uid.clone())),
        )
        .await;
    }

    #[tokio::test]
    #[ignore = "reads real conversations and one thread, refreshes session, no writes"]
    async fn live_chat() {
        let (client, project, uid) = account();
        timeout(Duration::from_secs(120), async {
            let inbox = client
                .conversations()
                .await
                .map_err(|_| ())
                .expect("REST inbox");
            let id = inbox.first().expect("no conversations").uid.clone();
            println!("Checking inbox");
            verify_resume(
                client.clone(),
                &project,
                uid.clone(),
                Topic::Conversations,
                Signal::Conversations(inbox),
            )
            .await;
            let messages = client
                .messages(&id)
                .await
                .map_err(|_| ())
                .expect("REST messages");
            println!("Checking one thread");
            verify_resume(
                client,
                &project,
                uid,
                Topic::Messages(id),
                Signal::Messages(messages),
            )
            .await;
        })
        .await
        .expect("chat timeout");
    }

    async fn verify_resume(
        client: Client,
        project: &str,
        uid: String,
        topic: Topic,
        expected: Signal,
    ) {
        let (tx, mut rx) = mpsc::channel(8);
        let mut first = true;
        let runner = supervise(
            client,
            Spec::new(project, topic),
            uid,
            tx,
            async |db, session, saved, tx, retry| {
                if !first {
                    assert!(!saved.token.is_empty());
                    return listen(db, session, saved, tx, retry).await;
                }
                first = false;
                let mut stream = connect(db, session, &[]).await.unwrap();
                let mut attempt = Attempt {
                    topic: db.topic.clone(),
                    ..Default::default()
                };
                while saved.token.is_empty() {
                    if let Some(signal) = stream.receive(&mut attempt, saved).await.unwrap() {
                        tx.send(signal).await.unwrap();
                    }
                }
                // Only disconnect this test's RPC. Let the normal supervisor recover.
                Err(Code::Unavailable)
            },
        );
        let verify = async {
            for resumed in [false, true] {
                if resumed {
                    assert!(matches!(rx.recv().await, Some(Signal::Offline)));
                }
                let received = rx.recv().await.expect("listener stopped");
                assert!(!matches!(received, Signal::Offline), "stream failed");
                assert!(received == expected, "snapshot differs from REST");
                println!("CURRENT resumed={resumed} REST match");
            }
        };
        tokio::select! {
            _ = runner => panic!("unexpected listener exit"),
            result = timeout(Duration::from_secs(50),verify) => result.expect("resume timed out"),
        }
    }
}
