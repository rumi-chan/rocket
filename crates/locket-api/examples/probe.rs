//! Step-0 probe: sign in, then make each read call exactly once and report what came back.
//! Prints counts and field NAMES only: never values, tokens or passwords.
//!
//!   cargo run -p locket-api --example probe -- path\to\config.toml
//!
//! config.toml needs `api_key` and `project_id`; optional `ios_bundle_id` for an iOS-restricted key.

use std::io::Write;

use base64::Engine;
use locket_api::{ApiConfig, Client, Conversation, Moment, Session, User, ordered_query};
use serde_json::{Value, json};

mod p2;
fn keys(v: Option<&Value>) -> String {
    match v.and_then(Value::as_object) {
        Some(o) => o
            .keys()
            .filter(|k| !k.starts_with('_'))
            .cloned()
            .collect::<Vec<_>>()
            .join(", "),
        None => "-".into(),
    }
}

fn list(v: &Value) -> &[Value] {
    v.as_array()
        .or_else(|| v.get("data").and_then(Value::as_array))
        .map_or(&[], Vec::as_slice)
}

const V3: &str = "https://www.googleapis.com/identitytoolkit/v3/relyingparty";
const V1: &str = "https://identitytoolkit.googleapis.com/v1";

/// POSTs to Identity Toolkit. Success bodies hold tokens and are never printed;
/// error bodies are printed whole (they carry the block reason, no secrets).
async fn identity(
    http: &reqwest::Client,
    label: &str,
    url: String,
    key: &str,
    body: &Value,
) -> Option<Value> {
    let resp = match http
        .post(url)
        .query(&[("key", key)])
        .json(body)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            println!("[{label}] ERR network: {e}");
            return None;
        }
    };
    let status = resp.status();
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    if status.is_success() {
        println!("[{label}] OK");
        Some(v)
    } else {
        println!(
            "[{label}] ERR HTTP {status}\n{}",
            serde_json::to_string_pretty(&v).unwrap_or_default()
        );
        None
    }
}

/// One request on the v3 route the Android app uses; only if that fails, one on v1.
async fn exchange(
    http: &reqwest::Client,
    key: &str,
    v3: &str,
    v1: &str,
    body: Value,
) -> Option<Value> {
    if let Some(v) = identity(
        http,
        &format!("auth v3 {v3}"),
        format!("{V3}/{v3}"),
        key,
        &body,
    )
    .await
    {
        return Some(v);
    }
    identity(
        http,
        &format!("auth v1 {v1}"),
        format!("{V1}/{v1}"),
        key,
        &body,
    )
    .await
}

fn session_from(r: &Value) -> Option<Session> {
    let id_token = r["idToken"].as_str()?.to_owned();
    let uid = match r["localId"].as_str() {
        Some(u) => u.to_owned(),
        None => {
            let payload = id_token.split('.').nth(1)?;
            let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(payload)
                .ok()?;
            serde_json::from_slice::<Value>(&bytes).ok()?["user_id"]
                .as_str()?
                .to_owned()
        }
    };
    let secs: i64 = r["expiresIn"].as_str()?.parse().ok()?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis() as i64;
    Some(Session {
        uid,
        id_token,
        refresh_token: r["refreshToken"].as_str()?.to_owned(),
        expires_at_ms: now + secs * 1000,
    })
}

async fn sign_in(http: &reqwest::Client, key: &str, id: &str, password: &str) -> Option<Session> {
    let r = if id.starts_with('+') {
        let resp = http
            .post("https://api.locketcamera.com/signInWithPhonePassword")
            .json(&json!({"data": {"phone": id, "password": password}}))
            .send()
            .await;
        let v: Value = match resp {
            Ok(r) => {
                let status = r.status();
                let v = r.json().await.unwrap_or(Value::Null);
                if !status.is_success() {
                    println!(
                        "[signInWithPhonePassword] ERR HTTP {status}\n{}",
                        serde_json::to_string_pretty(&v).unwrap_or_default()
                    );
                    return None;
                }
                v
            }
            Err(e) => {
                println!("[signInWithPhonePassword] ERR network: {e}");
                return None;
            }
        };
        let inner = v
            .get("data")
            .or_else(|| v.get("result"))
            .unwrap_or(&Value::Null);
        let Some(token) = inner["token"].as_str() else {
            println!(
                "[signInWithPhonePassword] no token; status={} errors={}",
                inner["status"], inner["errors"]
            );
            return None;
        };
        println!("[signInWithPhonePassword] OK");
        let body = json!({"token": token, "returnSecureToken": true});
        exchange(
            http,
            key,
            "verifyCustomToken",
            "accounts:signInWithCustomToken",
            body,
        )
        .await?
    } else {
        let body = json!({"email": id, "password": password, "returnSecureToken": true});
        exchange(
            http,
            key,
            "verifyPassword",
            "accounts:signInWithPassword",
            body,
        )
        .await?
    };
    let s = session_from(&r);
    if s.is_none() {
        println!("[auth] signed in but response fields unexpected: {}", {
            let mut k: Vec<_> = r
                .as_object()
                .map(|o| o.keys().cloned().collect())
                .unwrap_or_default();
            k.sort();
            k.join(", ")
        });
    }
    s
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let path = std::env::args().nth(1).expect("usage: probe <config.toml>");
    let cfg: toml::Table = std::fs::read_to_string(&path)
        .expect("read config")
        .parse()
        .expect("parse config");
    let get = |k: &str| {
        cfg.get(k)
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| panic!("{k} missing in config"))
    };
    let mut config = ApiConfig::new(get("api_key"), get("project_id"));
    config.ios_bundle_id = cfg
        .get("ios_bundle_id")
        .and_then(|v| v.as_str())
        .map(str::to_owned);
    let client = Client::new(config);

    print!("Email hoặc số điện thoại (+84...): ");
    std::io::stdout().flush().unwrap();
    let mut id = String::new();
    std::io::stdin().read_line(&mut id).unwrap();
    let id = id.trim();
    let password = rpassword::prompt_password("Mật khẩu: ").unwrap();

    if std::env::args().nth(2).as_deref() == Some("--p2-read") {
        let auth = if id.starts_with('+') {
            client.sign_in_phone(id, &password).await
        } else {
            client.sign_in_email(id, &password).await
        };
        drop(password);
        match auth {
            Ok(session) => p2::run(&client, &session.uid).await,
            Err(_) => println!("auth unavailable"),
        }
        return;
    }
    let api_key = get("api_key").to_owned();
    // iOS-restricted keys need the app's bundle ID on every request.
    let mut headers = reqwest::header::HeaderMap::new();
    if let Some(b) = cfg
        .get("ios_bundle_id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    {
        headers.insert(
            "X-Ios-Bundle-Identifier",
            b.parse()
                .expect("ios_bundle_id is not a valid header value"),
        );
        println!("[config] sending X-Ios-Bundle-Identifier");
    }
    let http = reqwest::Client::builder()
        .default_headers(headers)
        .build()
        .unwrap();
    let session = match sign_in(&http, &api_key, id, &password).await {
        Some(s) => s,
        None => return,
    };
    drop(password);
    client.set_session(session.clone());
    let uid = session.uid.clone();
    println!("[auth] OK uid={}…", &uid[..4.min(uid.len())]);

    let req = json!({"should_count_missed_moments": true, "last_fetch": 1, "include_group_moments": false});
    match client.call::<_, Value>("getLatestMomentV2", &req).await {
        Ok(v) => {
            let items = list(&v);
            let parsed = items.iter().filter_map(Moment::from_value).count();
            println!(
                "[getLatestMomentV2] OK status={} items={} parsed={parsed}",
                v["status"],
                items.len()
            );
            println!("    result keys: {}", keys(Some(&v)));
            println!("    item keys:   {}", keys(items.first()));
        }
        Err(e) => println!("[getLatestMomentV2] ERR {e}"),
    }

    let history = client
        .run_query(
            "locket",
            &format!("history/{uid}"),
            ordered_query("entries", "date", 24, None, None),
        )
        .await;
    let mut authors = Vec::new();
    match history {
        Ok(docs) => {
            let moments: Vec<Moment> = docs.iter().filter_map(Moment::from_value).collect();
            println!(
                "[history runQuery] OK docs={} parsed={}",
                docs.len(),
                moments.len()
            );
            println!("    doc keys: {}", keys(docs.first()));
            authors = moments
                .iter()
                .map(|m| m.user.clone())
                .filter(|u| *u != uid)
                .take(3)
                .collect();
            authors.dedup();
        }
        Err(e) => println!("[history runQuery] ERR {e}"),
    }

    let q = ordered_query("conversations", "latest_message.created_at", 50, None, None);
    match client
        .run_query("(default)", &format!("users/{uid}"), q)
        .await
    {
        Ok(docs) => {
            let parsed = docs.iter().filter_map(Conversation::from_value).count();
            println!(
                "[conversations runQuery] OK docs={} parsed={parsed}",
                docs.len()
            );
            println!("    doc keys:            {}", keys(docs.first()));
            println!(
                "    latest_message keys: {}",
                keys(docs.first().and_then(|d| d.get("latest_message")))
            );
        }
        Err(e) => println!("[conversations runQuery] ERR {e}"),
    }

    if !authors.is_empty() {
        match client
            .call::<_, Value>("fetchUsers", &json!({"user_uids": authors}))
            .await
        {
            Ok(v) => {
                let items = list(&v);
                let parsed = items.iter().filter_map(User::from_value).count();
                let shape = if v.is_array() { "array" } else { "object" };
                println!(
                    "[fetchUsers] OK shape={shape} items={} parsed={parsed}",
                    items.len()
                );
                println!("    result keys: {}", keys(Some(&v)));
                println!("    item keys:   {}", keys(items.first()));
            }
            Err(e) => println!("[fetchUsers] ERR {e}"),
        }
    }
}
