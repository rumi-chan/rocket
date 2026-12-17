use super::*;
use crate::{ApiConfig, Session};
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::*};

fn setup(s: &MockServer) -> (Client, Photo) {
    let mut cfg = ApiConfig::new("test", "test");
    cfg.functions_base = s.uri();
    let c = Client::new(cfg);
    c.set_session(Session {
        uid: "owner".into(),
        id_token: "T".into(),
        refresh_token: "R".into(),
        expires_at_ms: i64::MAX,
    });
    (
        c,
        Photo {
            jpeg: b"abc".to_vec(),
            gallery: false,
            caption: "  thử  ".into(),
            recipients: vec!["friend".into()],
        },
    )
}

async fn storage(s: &MockServer, session: &str) {
    Mock::given(method("POST"))
        .and(path("/o"))
        .and(header("authorization", "Firebase T"))
        .and(header("X-Goog-Upload-Command", "start"))
        .and(query_param("uploadType", "resumable"))
        .respond_with(ResponseTemplate::new(200).insert_header("X-Goog-Upload-URL", session))
        .expect(1)
        .mount(s)
        .await;
}

#[tokio::test]
async fn no_writes_for_empty_audience_or_cancelled_session() {
    let s = MockServer::start().await;
    let (c, mut p) = setup(&s);
    p.recipients.clear();
    assert_eq!(c.publish(&s.uri(), p, || true).await, Err(Failure::Upload));
    assert_eq!(
        c.publish(&s.uri(), setup(&s).1, || false).await,
        Err(Failure::Upload)
    );
    assert!(s.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn session_cannot_redirect_credentials() {
    let s = MockServer::start().await;
    let other = MockServer::start().await;
    storage(&s, &other.uri()).await;
    let (c, p) = setup(&s);
    assert_eq!(
        c.publish(&format!("{}/o", s.uri()), p, || true).await,
        Err(Failure::Upload)
    );
    assert!(other.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn storage_metadata_and_single_publish() {
    for (reply, expected) in [
        (json!({"result":{"status":200,"data":{}}}), Ok(())),
        (json!({"data":{"status":451}}), Err(Failure::Rejected)),
        (json!({"result":{}}), Err(Failure::Unknown)),
    ] {
        let s = MockServer::start().await;
        storage(&s, &format!("{}/session", s.uri())).await;
        Mock::given(method("POST"))
            .and(path("/session"))
            .and(body_bytes(b"abc".to_vec()))
            .and(header("X-Goog-Upload-Offset", "0"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(1)
            .mount(&s)
            .await;
        Mock::given(method("GET"))
            .and(header("authorization", "Firebase T"))
            .respond_with(|req: &wiremock::Request| {
                let name = req
                    .url
                    .path()
                    .strip_prefix("/o/")
                    .unwrap()
                    .replace("%2F", "/");
                assert!(
                    name.starts_with("users/owner/moments/thumbnails/") && name.ends_with(".jpg")
                );
                ResponseTemplate::new(200)
                    .set_body_json(json!({"name":name,"downloadTokens":"one,two"}))
            })
            .expect(1)
            .mount(&s)
            .await;
        Mock::given(path("/postMomentV2"))
            .and(header("authorization", "Bearer T"))
            .respond_with(ResponseTemplate::new(200).set_body_json(reply))
            .expect(1)
            .mount(&s)
            .await;
        let (c, p) = setup(&s);
        let result = c.publish(&format!("{}/o", s.uri()), p, || true).await;
        let calls = s.received_requests().await.unwrap();
        assert_eq!(
            calls[1].headers["x-goog-upload-command"],
            "upload, finalize"
        );
        assert_eq!(result, expected);
        let data = &calls[3].body_json::<Value>().unwrap()["data"];
        let name = calls[0].body_json::<Value>().unwrap()["name"]
            .as_str()
            .unwrap()
            .replace('/', "%2F");
        assert_eq!(
            data,
            &json!({"thumbnail_url":format!("{}/o/{name}?alt=media&token=one",s.uri()),"recipients":["friend"],"caption":"thử","overlays":[],"md5":format!("{:x}",md5::compute("YWJj"))})
        );
    }
}
#[test]
fn gallery_uses_timestamp_after_base64() {
    assert_eq!(
        digest(b"abc", Some(123)),
        format!("{:x}", md5::compute("YWJj_123"))
    );
}
