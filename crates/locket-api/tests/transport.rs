use std::time::{SystemTime, UNIX_EPOCH};

use locket_api::{ApiConfig, Client, Error, Friend, Session};
use serde_json::{Value, json};
use wiremock::matchers::{body_json, body_partial_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

fn cfg(server: &MockServer) -> ApiConfig {
    let mut c = ApiConfig::new("KEY", "proj");
    c.functions_base = server.uri();
    c.identity_base = server.uri();
    c.securetoken_base = server.uri();
    c.firestore_base = server.uri();
    c
}

fn client_with_session(server: &MockServer, expires_at_ms: i64) -> Client {
    let c = Client::new(cfg(server));
    c.set_session(Session {
        uid: "u1".into(),
        id_token: "T".into(),
        refresh_token: "R".into(),
        expires_at_ms,
    });
    c
}

fn fresh(server: &MockServer) -> Client {
    client_with_session(server, now_ms() + 3_600_000)
}

async fn mount_refresh(server: &MockServer, times: u64) {
    Mock::given(method("POST"))
        .and(path("/token"))
        .and(query_param("key", "KEY"))
        .and(body_json(
            json!({"grantType": "refresh_token", "refreshToken": "R"}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "T2", "refresh_token": "R2", "expires_in": "3600",
            "token_type": "Bearer", "user_id": "u1"})))
        .expect(times)
        .mount(server)
        .await;
}

#[tokio::test]
async fn call_wraps_data_and_sends_bearer() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/reactToMoment"))
        .and(header("authorization", "Bearer T"))
        .and(body_json(json!({"data": {"x": 1}})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"result": {"ok": true}})))
        .expect(1)
        .mount(&server)
        .await;
    let r: Value = fresh(&server)
        .call("reactToMoment", &json!({"x": 1}))
        .await
        .unwrap();
    assert_eq!(r, json!({"ok": true}));
}

#[tokio::test]
async fn app_level_error_in_200_is_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/getLatestMomentV2"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(
                json!({"result": {"status": 403, "errors": ["App version too old"]}}),
            ),
        )
        .mount(&server)
        .await;
    let r = fresh(&server)
        .call::<_, Value>("getLatestMomentV2", &json!({}))
        .await;
    match r {
        Err(Error::Server { status, message }) => {
            assert_eq!(status, 403);
            assert_eq!(message, "App version too old");
        }
        other => panic!("expected Server error, got {other:?}"),
    }
}

#[tokio::test]
async fn expired_token_refreshes_before_call() {
    let server = MockServer::start().await;
    mount_refresh(&server, 1).await;
    Mock::given(method("POST"))
        .and(path("/f"))
        .and(header("authorization", "Bearer T2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"result": 1})))
        .expect(1)
        .mount(&server)
        .await;
    let c = client_with_session(&server, now_ms() + 60_000);
    let r: i64 = c.call("f", &json!({})).await.unwrap();
    assert_eq!(r, 1);
    let s = c.session().unwrap();
    assert_eq!(s.refresh_token, "R2");
    assert!(s.expires_at_ms > now_ms() + 3_500_000);
}

#[tokio::test]
async fn http_401_refreshes_once_and_retries() {
    let server = MockServer::start().await;
    mount_refresh(&server, 1).await;
    Mock::given(method("POST"))
        .and(path("/f"))
        .and(header("authorization", "Bearer T"))
        .respond_with(ResponseTemplate::new(401))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/f"))
        .and(header("authorization", "Bearer T2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": "ok"})))
        .expect(1)
        .mount(&server)
        .await;
    let r: String = fresh(&server).call("f", &json!({})).await.unwrap();
    assert_eq!(r, "ok");
}

#[tokio::test]
async fn refresh_rejected_is_session_expired() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(
            ResponseTemplate::new(400)
                .set_body_json(json!({"error": {"message": "TOKEN_EXPIRED"}})),
        )
        .mount(&server)
        .await;
    let c = client_with_session(&server, 0);
    let r = c.call::<_, Value>("f", &json!({})).await;
    assert!(matches!(r, Err(Error::SessionExpired)), "{r:?}");
}

#[tokio::test]
async fn run_query_decodes_and_skips_empty() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(
            "/projects/proj/databases/locket/documents/history/u1:runQuery",
        ))
        .and(header("authorization", "Bearer T"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"document": {"name": "projects/proj/databases/locket/documents/history/u1/entries/m1",
                          "fields": {"caption": {"stringValue": "hi"}}}, "readTime": "x"},
            {"readTime": "x"}
        ])))
        .expect(1)
        .mount(&server)
        .await;
    let docs = fresh(&server)
        .run_query("locket", "history/u1", json!({"structuredQuery": {}}))
        .await
        .unwrap();
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0]["_id"], "m1");
    assert_eq!(docs[0]["caption"], "hi");
}

#[tokio::test]
async fn sign_in_email_builds_session() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/verifyPassword"))
        .and(query_param("key", "KEY"))
        .and(body_json(
            json!({"email": "a@b.c", "password": "pw", "returnSecureToken": true}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "idToken": "I", "refreshToken": "R", "expiresIn": "3600", "localId": "u1"})))
        .mount(&server)
        .await;
    let c = Client::new(cfg(&server));
    let s = c.sign_in_email("a@b.c", "pw").await.unwrap();
    assert_eq!(s.uid, "u1");
    assert_eq!(s.id_token, "I");
    let exp = now_ms() + 3_600_000;
    assert!((s.expires_at_ms - exp).abs() < 10_000);
    assert_eq!(c.session().unwrap().uid, "u1");
}

#[tokio::test]
async fn sign_in_phone_exchanges_custom_token() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/signInWithPhonePassword"))
        .and(body_json(
            json!({"data": {"phone": "+84901", "password": "pw"}}),
        ))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"result": {"status": 200, "token": "CT"}})),
        )
        .mount(&server)
        .await;
    // payload {"user_id":"u9"} base64url
    let jwt = "h.eyJ1c2VyX2lkIjoidTkifQ.s";
    Mock::given(method("POST"))
        .and(path("/verifyCustomToken"))
        .and(body_json(json!({"token": "CT", "returnSecureToken": true})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "idToken": jwt, "refreshToken": "R", "expiresIn": "3600"})))
        .mount(&server)
        .await;
    let s = Client::new(cfg(&server))
        .sign_in_phone("+84901", "pw")
        .await
        .unwrap();
    assert_eq!(s.uid, "u9");
}

#[tokio::test]
async fn latest_moment_omits_missing_sync_token() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/getLatestMomentV2"))
        .and(body_json(json!({"data": {"should_count_missed_moments": true, "last_fetch": 1,
            "include_group_moments": false}})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"result": {"status": 200, "data": [
            {"canonical_uid": "m1", "user": "u2", "date": {"_seconds": 1, "_nanoseconds": 0}, "thumbnail_url": "t"}]}})))
        .expect(1)
        .mount(&server)
        .await;
    let r = fresh(&server).latest_moment(None).await.unwrap();
    assert_eq!(r.status, Some(200));
    assert_eq!(r.moments[0].uid, "m1");
}

fn history_doc(i: usize) -> Value {
    json!({"document": {"name": format!("projects/proj/databases/locket/documents/history/u1/entries/m{i}"),
        "fields": {"user": {"stringValue": "u2"}, "thumbnail_url": {"stringValue": "t"},
                   "date": {"timestampValue": format!("2026-12-10T00:00:{:02}Z", 59 - i)}}}})
}

#[tokio::test]
async fn history_page_returns_cursor_only_when_full() {
    let server = MockServer::start().await;
    let full: Vec<Value> = (0..24).map(history_doc).collect();
    Mock::given(method("POST"))
        .and(path(
            "/projects/proj/databases/locket/documents/history/u1:runQuery",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(full))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    let c = fresh(&server);
    let (items, cursor) = c.history_page(None, None).await.unwrap();
    assert_eq!(items.len(), 24);
    let cursor = cursor.unwrap();
    assert_eq!(
        cursor.doc_name,
        "projects/proj/databases/locket/documents/history/u1/entries/m23"
    );
    assert_eq!(cursor.date_rfc3339, "2026-12-10T00:00:36Z");

    let short: Vec<Value> = (0..3).map(history_doc).collect();
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(short))
        .mount(&server)
        .await;
    let (items, cursor) = c.history_page(Some(&cursor), None).await.unwrap();
    assert_eq!(items.len(), 3);
    assert!(cursor.is_none());
}

#[tokio::test]
async fn send_message_reply_carries_moment_uid() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/sendChatMessageV2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"result": {"status": 200}})))
        .expect(1)
        .mount(&server)
        .await;
    fresh(&server)
        .send_message("u2", "nice", Some("m1"))
        .await
        .unwrap();
    let req = &server.received_requests().await.unwrap()[0];
    let body: Value = serde_json::from_slice(&req.body).unwrap();
    assert_eq!(body["data"]["moment_uid"], "m1");
    assert_eq!(body["data"]["receiver_uid"], "u2");
    assert_eq!(body["data"]["msg"], "nice");
    assert_eq!(body["data"]["client_token"].as_str().unwrap().len(), 36);
}

#[tokio::test]
async fn google_error_reason_is_kept() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/verifyPassword"))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({"error": {
            "code": 403, "message": "Permission denied on the service.", "status": "PERMISSION_DENIED",
            "details": [{"@type": "type.googleapis.com/google.rpc.ErrorInfo",
                         "reason": "API_KEY_ANDROID_APP_BLOCKED", "domain": "googleapis.com"}]}})))
        .mount(&server)
        .await;
    let r = Client::new(cfg(&server)).sign_in_email("a@b.c", "pw").await;
    match r {
        Err(Error::Server {
            status: 403,
            message,
        }) => {
            assert_eq!(
                message,
                "Permission denied on the service. (API_KEY_ANDROID_APP_BLOCKED)"
            )
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn ios_bundle_id_sent_on_sign_in_and_refresh() {
    let server = MockServer::start().await;
    for p in ["/verifyPassword", "/token"] {
        Mock::given(method("POST"))
            .and(path(p))
            .and(header("x-ios-bundle-identifier", "com.example.app"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "idToken": "I", "refreshToken": "R", "expiresIn": "3600", "localId": "u1",
                "access_token": "T2", "expires_in": "3600"})))
            .expect(1)
            .mount(&server)
            .await;
    }
    let mut cfg = cfg(&server);
    cfg.ios_bundle_id = Some("com.example.app".into());
    let c = Client::new(cfg);
    c.sign_in_email("a@b.c", "pw").await.unwrap();
    c.restore("u1".into(), "R".into());
    Mock::given(method("POST"))
        .and(path("/f"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"result": 1})))
        .mount(&server)
        .await;
    let _: i64 = c.call("f", &json!({})).await.unwrap();
}

#[tokio::test]
async fn friends_queries_default_db_under_my_user() {
    let server = MockServer::start().await;
    let doc = |id: &str, user: &str, hidden: Option<bool>| {
        let mut fields = json!({"user": {"stringValue": user}});
        if let Some(h) = hidden {
            fields["hidden"] = json!({"booleanValue": h});
        }
        json!({"document": {"name": format!("projects/proj/databases/(default)/documents/users/u1/friends/{id}"),
            "fields": fields}})
    };
    Mock::given(method("POST"))
        .and(path(
            "/projects/proj/databases/(default)/documents/users/u1:runQuery",
        ))
        .and(body_json(
            json!({"structuredQuery": {"from": [{"collectionId": "friends"}]}}),
        ))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!([doc("d1", "a", None), doc("d2", "b", Some(true))])),
        )
        .expect(1)
        .mount(&server)
        .await;
    let friends = fresh(&server).friends().await.unwrap();
    assert_eq!(
        friends,
        [
            Friend {
                uid: "a".into(),
                hidden: false
            },
            Friend {
                uid: "b".into(),
                hidden: true
            }
        ]
    );
}

#[tokio::test]
async fn history_page_for_author_queries_my_history() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(
            "/projects/proj/databases/locket/documents/history/u1:runQuery",
        ))
        .and(body_partial_json(
            json!({"structuredQuery": {"where": {"fieldFilter": {
            "field": {"fieldPath": "user"}, "op": "EQUAL", "value": {"stringValue": "f1"}}}}}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([history_doc(0)])))
        .expect(1)
        .mount(&server)
        .await;
    let (items, cursor) = fresh(&server).history_page(None, Some("f1")).await.unwrap();
    assert_eq!(items.len(), 1);
    assert!(cursor.is_none());
}

#[test]
fn p2_profile_optional_username() {
    let legacy = locket_api::User::from_value(&json!({"uid":"u"})).unwrap();
    let current = locket_api::User::from_value(&json!({"uid":"u","username":"an"})).unwrap();
    assert_eq!(legacy.username, None);
    assert_eq!(current.username.as_deref(), Some("an"));
}
#[tokio::test]
async fn p2_reads() {
    let server = MockServer::start().await;
    let client = fresh(&server);
    for (route, body) in [
        (
            "/getMomentViews",
            json!({"result":{"data":{"moment_views":[]}}}),
        ),
        (
            "/projects/proj/databases/(default)/documents/moments/m:runQuery",
            json!([]),
        ),
        (
            "/projects/proj/databases/locket/documents/history/u1:runQuery",
            json!([]),
        ),
    ] {
        Mock::given(method("POST"))
            .and(path(route))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .expect(1)
            .mount(&server)
            .await;
    }
    client.moment_views("m", None).await.unwrap();
    client.moment_reactions("m").await.unwrap();
    client.history_page(None, Some("u1")).await.unwrap();
    let req = server.received_requests().await.unwrap();
    assert_eq!(req.len(), 3);
    assert_eq!(
        req[0].body_json::<Value>().unwrap()["data"],
        json!({"moment_uid":"m"})
    );
    assert_eq!(
        req[1].body_json::<Value>().unwrap()["structuredQuery"]["from"][0]["collectionId"],
        "reactions"
    );
    assert_eq!(
        req[2].body_json::<Value>().unwrap()["structuredQuery"]["where"]["fieldFilter"]["value"]["stringValue"],
        "u1"
    );
}

#[tokio::test]
async fn profile_trim_and_ambiguous_write() {
    let s = MockServer::start().await;
    Mock::given(path("/changeProfileInfo"))
        .and(body_json(
            json!({"data":{"first_name":"An","last_name":"Le"}}),
        ))
        .respond_with(ResponseTemplate::new(503))
        .expect(1)
        .mount(&s)
        .await;
    assert!(fresh(&s).change_name(" An ", " Le ").await.is_err());
    assert_eq!(s.received_requests().await.unwrap().len(), 1);
}
#[test]
fn profile_gate() {
    use locket_api::profile::*;
    assert_eq!(capability(ProfileField::Name), Capability::Verified);
    for field in [ProfileField::Username, ProfileField::Avatar] {
        assert!(!capability(field).allows_save());
    }
}

#[tokio::test]
async fn name_requires_both_fields() {
    let s = MockServer::start().await;
    let c = fresh(&s);
    for (first, last) in [("An", ""), ("An", "  "), ("", "Le"), (" ", "  ")] {
        assert!(c.change_name(first, last).await.is_err());
    }
    assert!(s.received_requests().await.unwrap().is_empty());
    Mock::given(path("/changeProfileInfo"))
        .and(body_json(
            json!({"data":{"first_name":"An","last_name":"Lê"}}),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"result":{"success":true}})))
        .expect(1)
        .mount(&s)
        .await;
    c.change_name(" An ", " Lê ").await.unwrap();
}
#[tokio::test]
async fn view_refresh_uses_firestore_timestamp() {
    let s = MockServer::start().await;
    Mock::given(path("/getMomentViews")).and(body_json(json!({"data":{"moment_uid":"m","end_before":{"_seconds":123,"_nanoseconds":456000000}}}))).respond_with(ResponseTemplate::new(200).set_body_json(json!({"result":{"data":{"moment_views":[]}}}))).expect(1).mount(&s).await;
    fresh(&s).moment_views("m", Some(123456)).await.unwrap();
}
