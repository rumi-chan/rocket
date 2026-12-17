//! Opt-in, read-only Firestore Listen experiment. Never print payloads or auth errors.
use googleapis_tonic_google_firestore_v1::google::firestore::v1::{
    Cursor, ListenRequest, StructuredQuery, Target, Value,
    firestore_client::FirestoreClient,
    listen_request::TargetChange::AddTarget,
    listen_response::ResponseType,
    structured_query::{CollectionSelector, Direction, FieldReference, Order},
    target::{QueryTarget, TargetType, query_target::QueryType},
    target_change::TargetChangeType as Change,
    value::ValueType,
};
use locket_api::{ApiConfig, Client, ordered_query};
use prost_types::Timestamp;
use std::{
    collections::HashSet,
    time::{Duration, Instant, SystemTime},
};
use tokio::{sync::mpsc, time::timeout};
use tokio_stream::wrappers::ReceiverStream;
use tonic::{
    Request,
    transport::{ClientTlsConfig, Endpoint},
};

#[allow(dead_code)]
#[path = "../src/config.rs"]
mod config;

const HEAD: i32 = 2;
const NEWER: i32 = 4;
type Result<T> = std::result::Result<T, &'static str>;

fn query(bound: Option<Cursor>) -> StructuredQuery {
    StructuredQuery {
        from: vec![CollectionSelector {
            collection_id: "entries".into(),
            all_descendants: false,
        }],
        order_by: vec![Order {
            field: Some(FieldReference {
                field_path: "date".into(),
            }),
            direction: Direction::Descending.into(),
        }],
        limit: bound.is_none().then_some(2),
        end_at: bound,
        ..Default::default()
    }
}

fn boundary(date: Option<Timestamp>, start: Timestamp) -> Cursor {
    // DESC endBefore excludes the first page's newest timestamp.
    Cursor {
        before: date.is_some(),
        values: vec![Value {
            value_type: Some(ValueType::TimestampValue(date.unwrap_or(start))),
        }],
    }
}

fn grpc_error(status: tonic::Status) -> &'static str {
    eprintln!("gRPC code={:?}", status.code());
    "Firestore Listen failed"
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let seconds = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "90".into())
        .parse::<u64>()
        .ok()
        .filter(|s| (1..=1800).contains(s))
        .ok_or("expected 1..1800 seconds")?;
    timeout(Duration::from_secs(seconds + 40), run(seconds))
        .await
        .map_err(|_| "setup timeout")?
}

async fn run(seconds: u64) -> Result<()> {
    let dir = config::data_dir();
    let cfg: config::Config = toml::from_str(
        &std::fs::read_to_string(dir.join("config.toml")).map_err(|_| "missing config")?,
    )
    .map_err(|_| "bad config")?;
    #[derive(serde::Deserialize)]
    struct State {
        uid: String,
    }
    let State { uid } = serde_json::from_slice(
        &std::fs::read(dir.join("state.json")).map_err(|_| "missing state")?,
    )
    .map_err(|_| "sign into Rocket first")?;
    let entry = keyring::Entry::new("Rocket", &uid).map_err(|_| "keyring unavailable")?;
    let token = entry.get_password().map_err(|_| "missing Rocket session")?;
    let db = format!("projects/{}/databases/locket", cfg.project_id);
    let mut api = ApiConfig::new(cfg.api_key, cfg.project_id);
    api.ios_bundle_id = (!cfg.ios_bundle_id.is_empty()).then_some(cfg.ios_bundle_id);
    let rest = Client::new(api);
    rest.restore(uid.clone(), token.clone());
    let parent = format!("history/{uid}");
    let start = Timestamp::from(SystemTime::now());
    let rows = rest
        .run_query(
            "locket",
            &parent,
            ordered_query("entries", "date", 2, None, None),
        )
        .await;
    let session = rest.session().ok_or("missing session")?;
    if session.uid != uid {
        return Err("account changed");
    }
    if token != session.refresh_token {
        eprintln!("refresh token rotated, Rocket may need sign-in");
    }
    let rows = rows.map_err(|_| "session refresh or REST failed")?;
    let expected = rows
        .iter()
        .map(|r| r["_name"].as_str().ok_or("missing name"))
        .collect::<Result<HashSet<_>>>()?;
    let date = rows
        .first()
        .map(|r| {
            r["date"]
                .as_str()
                .and_then(|s| s.parse().ok())
                .ok_or("invalid date")
        })
        .transpose()?;
    println!("REST head={}", expected.len());

    let clock = Instant::now();
    let channel = Endpoint::from_static("https://firestore.googleapis.com")
        .tls_config(ClientTlsConfig::new().with_webpki_roots())
        .map_err(|_| "TLS config")?
        .connect()
        .await
        .map_err(|_| "TLS connection failed")?;
    let mut client = FirestoreClient::new(channel);
    let (tx, rx) = mpsc::channel(2);
    for (target_id, q) in [
        (HEAD, query(None)),
        (NEWER, query(Some(boundary(date, start)))),
    ] {
        tx.send(ListenRequest {
            database: db.clone(),
            target_change: Some(AddTarget(Target {
                target_id,
                target_type: Some(TargetType::Query(QueryTarget {
                    parent: format!("{db}/documents/{parent}"),
                    query_type: Some(QueryType::StructuredQuery(q)),
                })),
                ..Default::default()
            })),
            ..Default::default()
        })
        .await
        .map_err(|_| "request stream closed")?;
    }
    let mut req = Request::new(ReceiverStream::new(rx));
    let mut auth = format!("Bearer {}", session.id_token)
        .parse::<tonic::metadata::AsciiMetadataValue>()
        .map_err(|_| "invalid token")?;
    auth.set_sensitive(true);
    req.metadata_mut().insert("authorization", auth);
    req.metadata_mut().insert(
        "google-cloud-resource-prefix",
        db.parse().map_err(|_| "bad database")?,
    );
    let mut stream = client.listen(req).await.map_err(grpc_error)?.into_inner();
    let mut current = HashSet::new();
    let mut head = HashSet::new();
    let mut newer = HashSet::new();
    let mut updates = 0;
    let mut checkpoints = 0;
    let mut deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let msg = tokio::select! {
            _ = tokio::time::sleep_until(deadline) => break,
            next = stream.message() => next.map_err(grpc_error)?.ok_or("stream ended")?,
        };
        let live = current.contains(&HEAD) && current.contains(&NEWER);
        match msg.response_type.ok_or("empty response")? {
            ResponseType::TargetChange(c) => {
                let kind = c.target_change_type();
                if kind == Change::Remove || c.cause.is_some() {
                    eprintln!("removed code={:?}", c.cause.map(|v| v.code));
                    return Err("target removed");
                }
                if kind == Change::Reset {
                    return Err("reset requires new snapshot");
                }
                if kind == Change::Current {
                    current.extend(c.target_ids);
                    println!(
                        "CURRENT targets={} elapsed_ms={}",
                        current.len(),
                        clock.elapsed().as_millis()
                    );
                    if !live && current.contains(&HEAD) && current.contains(&NEWER) {
                        let matches =
                            head.iter().map(String::as_str).collect::<HashSet<_>>() == expected;
                        println!(
                            "snapshot head={} rest_match={matches} newer={} watching_s={seconds}",
                            head.len(),
                            newer.len()
                        );
                        deadline = tokio::time::Instant::now() + Duration::from_secs(seconds);
                    }
                } else if live && kind == Change::NoChange && !c.resume_token.is_empty() {
                    checkpoints += 1;
                    println!(
                        "checkpoint={checkpoints} elapsed_ms={}",
                        clock.elapsed().as_millis()
                    );
                }
            }
            ResponseType::DocumentChange(c) => {
                let name = c.document.ok_or("missing document")?.name;
                if c.target_ids.contains(&HEAD) {
                    head.insert(name.clone());
                }
                if c.target_ids.contains(&NEWER) && newer.insert(name) && live {
                    updates += 1;
                    println!("newer document elapsed_ms={}", clock.elapsed().as_millis());
                }
            }
            ResponseType::DocumentDelete(_) | ResponseType::DocumentRemove(_) => {
                println!("document left query")
            }
            ResponseType::Filter(_) => println!("existence filter"),
        }
    }
    drop(tx);
    if !current.contains(&HEAD) || !current.contains(&NEWER) {
        return Err("CURRENT timeout");
    }
    println!("watch complete checkpoints={checkpoints} unique_newer_after_current={updates}");
    Ok(())
}

#[test]
fn android_window() {
    let start = Timestamp {
        seconds: 10,
        nanos: 0,
    };
    let latest = Timestamp {
        seconds: 9,
        nanos: 42,
    };
    let q = query(Some(boundary(Some(latest), start)));
    assert_eq!(q.order_by[0].direction(), Direction::Descending);
    assert_eq!(q.limit, None);
    let end = q.end_at.unwrap();
    assert!(end.before);
    assert_eq!(
        end.values[0].value_type,
        Some(ValueType::TimestampValue(latest))
    );
    assert!(!boundary(None, start).before);
    assert_eq!(query(None).limit, Some(2));
}
