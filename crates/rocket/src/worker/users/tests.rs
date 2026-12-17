use super::*;
fn output() -> (Out, mpsc::Receiver<Event>) {
    let (tx, rx) = mpsc::channel();
    (
        Out {
            tx,
            wake: Arc::new(|| {}),
        },
        rx,
    )
}
fn person(id: &str) -> User {
    User {
        uid: id.into(),
        first_name: "Mai".into(),
        last_name: "Trần".into(),
        username: Some("mai".into()),
        profile_picture_url: Some("https://example.org/avatar".into()),
    }
}

#[tokio::test]
async fn restored_profiles_do_not_trigger_duplicate_fetches() {
    let server = wiremock::MockServer::start().await;
    let mut cfg = ApiConfig::new("test", "test");
    cfg.functions_base = server.uri();
    let client = Client::new(cfg);
    client.set_session(locket_api::Session {
        uid: "owner".into(),
        id_token: "test".into(),
        refresh_token: "test".into(),
        expires_at_ms: i64::MAX,
    });
    let dir = tempfile::tempdir().unwrap();
    let t = now();
    let mut d = Directory::load(dir.path(), "owner".into(), t);
    for id in ["owner", "friend"] {
        d.disk.entries.insert(id.into(), (t, person(id)));
    }
    d.save().unwrap();
    let s = Session::new();
    let (out, rx) = output();
    let tx = start(dir.path(), "owner".into(), s.clone(), client, out);
    assert!(
        matches!(rx.try_recv(),Ok(Event::Users(session,us)) if session.same(&s) && us.contains(&(t, person("friend"))))
    );
    tx.send(Request::Lookup(vec!["owner".into(), "friend".into()], None))
        .unwrap();
    tx.send(Request::Profile(RequestKey::new(s.clone(), None)))
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(matches!(rx.try_recv(),Ok(Event::Profile(_,Some(u),false)) if u==person("owner")));
    assert!(server.received_requests().await.unwrap().is_empty());
    s.cancel();
}

#[test]
fn restored_profiles_refresh_after_five_minutes_or_six_hours() {
    let dir = tempfile::tempdir().unwrap();
    let t = 1_800_000_000;
    let mut d = Directory::load(dir.path(), "owner".into(), t);
    for id in ["owner", "friend"] {
        d.disk.entries.insert(id.into(), (t, person(id)));
    }
    d.save().unwrap();
    for (id, ttl) in [("owner", 300), ("friend", 6 * 3600)] {
        let mut d = Directory::load(dir.path(), "owner".into(), t + ttl - 1);
        d.queue(id.into(), t + ttl - 1, None);
        assert!(d.batch().is_empty());
        d.queue(id.into(), t + ttl, None);
        assert_eq!(d.batch(), [id]);
    }
}

#[test]
fn missing_profile_is_not_cached_as_success_or_retried_on_every_poll() {
    let dir = tempfile::tempdir().unwrap();
    let t = 1_800_000_000;
    let mut d = Directory::load(dir.path(), "a".into(), t);
    let (out, _) = output();
    d.complete(
        vec!["a".into(), "b".into()],
        Ok(vec![person("a")]),
        t,
        &out,
        &Session::new(),
    );
    d.queue("b".into(), t + 30, None);
    assert!(d.batch().is_empty());
    d.queue("b".into(), t + 301, None);
    assert_eq!(d.batch(), ["b"]);
    assert!(!d.disk.entries.contains_key("b"));
}
#[test]
fn cache_survives_restart_scoped_to_owner_and_returns_stale_when_limited() {
    let dir = tempfile::tempdir().unwrap();
    let (out, rx) = output();
    let s = Session::new();
    let t = 1_800_000_000;
    let load = |owner: &str, at| Directory::load(dir.path(), owner.into(), at);
    let mut d = load("a", t);
    d.complete(
        vec!["a".into(), "b".into()],
        Ok(vec![person("a"), person("b")]),
        t,
        &out,
        &s,
    );
    d.save().unwrap();
    assert!(matches!(rx.recv().unwrap(),Event::Users(_,us) if us.len()==2));
    let mut d = load("a", t + 1);
    for id in ["a", "b", "b"] {
        d.queue(id.into(), t + 1, None)
    }
    assert!(d.batch().is_empty());
    assert!(load("other", t + 1).disk.entries.is_empty());
    let mut d = load("a", t + DAY);
    d.request(
        Request::Profile(RequestKey::new(s.clone(), None)),
        t + DAY,
        &out,
    );
    let batch = d.batch();
    assert_eq!(batch, ["a"]);
    d.complete(
        batch,
        Err(Error::Server {
            status: 400,
            message: "Too many requests".into(),
        }
        .into()),
        t + DAY,
        &out,
        &s,
    );
    assert!(matches!(rx.recv().unwrap(), Event::UsersLimited(_, 60)));
    assert!(matches!(rx.recv().unwrap(),Event::Profile(_,Some(u),true) if u==person("a")));
    d.save().unwrap();
    let d = load("a", t + DAY + 1);
    assert_eq!(d.disk.retry_at, t + DAY + 60);
    assert_eq!(d.disk.entries["b"].1, person("b"));
    assert!(load("a", t + 31 * DAY).disk.entries.is_empty());
    std::fs::write(&d.file, b"{bad").unwrap();
    assert!(load("a", t).disk.entries.is_empty());
}
#[test]
fn retries_keep_failed_ids_and_cooldown_doubles_until_success() {
    let dir = tempfile::tempdir().unwrap();
    let (out, _) = output();
    let s = Session::new();
    let mut t = 1_800_000_000;
    let mut d = Directory::load(dir.path(), "a".into(), t);
    d.request(Request::Lookup(vec!["b".into(), "b".into()], None), t, &out);
    for wait in [60, 120, 240, 480, 960, 1800, 1800] {
        let batch = d.batch();
        assert_eq!(batch, ["b"]);
        d.complete(
            batch,
            Err(Error::Server {
                status: 429,
                message: String::new(),
            }
            .into()),
            t,
            &out,
            &s,
        );
        t += wait;
        assert_eq!(d.disk.retry_at, t);
    }
    let batch = d.batch();
    d.complete(batch, Ok(vec![person("b")]), t, &out, &s);
    assert_eq!(d.disk.delay, 0);
    assert_eq!(d.disk.retry_at, 0);
    d.queue("b".into(), t + 1, None);
    assert!(d.batch().is_empty());
}
#[test]
fn closing_activity_during_backoff_keeps_only_shared_lookups() {
    let dir = tempfile::tempdir().unwrap();
    let (out, _) = output();
    let s = Session::new();
    let t = 1_800_000_000;
    let mut d = Directory::load(dir.path(), "owner".into(), t);
    let k = RequestKey::new(s.clone(), Some("photo".into()));
    d.request(Request::Lookup(vec!["feed".into()], None), t, &out);
    let mut ids = (0..USERS_BATCH + 1)
        .map(|i| i.to_string())
        .collect::<Vec<_>>();
    ids.extend(["feed".into(), "chat".into()]);
    d.request(Request::Lookup(ids, Some(k.clone())), t, &out);
    d.request(Request::Lookup(vec!["chat".into()], None), t, &out);
    let first = d.batch();
    assert_eq!(first.len(), USERS_BATCH);
    d.complete(first, Err(FetchFailure::Limited), t, &out, &s);
    k.cancel();
    assert_eq!(d.batch(), ["chat", "feed"]);
}

#[test]
fn saved_name_readback_bypasses_cached_owner_and_finishes_after_generic_updates() {
    let dir = tempfile::tempdir().unwrap();
    let (out, rx) = output();
    let s = Session::new();
    let t = 1_800_000_000;
    let mut d = Directory::load(dir.path(), "a".into(), t);
    d.disk.entries.insert("a".into(), (t, person("a")));
    d.request(
        Request::ReadBack(
            RequestKey::new(s.clone(), None),
            Some(("New".into(), "Name".into())),
        ),
        t + 1,
        &out,
    );
    assert!(rx.try_recv().is_err());
    let batch = d.batch();
    assert_eq!(batch, ["a"]);
    d.complete(batch, Ok(vec![person("a")]), t + 1, &out, &s);
    assert!(matches!(rx.recv().unwrap(), Event::Users(..)));
    assert!(matches!(
        rx.recv().unwrap(),
        Event::SavedName(_, true, Some(_))
    ));
    d.request(Request::Profile(RequestKey::new(s, None)), t + 2, &out);
    assert_eq!(d.batch(), ["a"]);
}
