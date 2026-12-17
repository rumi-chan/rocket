//! HTTP transport: Locket callables (`POST {functions_base}/<name>`) and Firestore `runQuery`.

use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use reqwest::{RequestBuilder, Response, StatusCode};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::{ApiConfig, Error, Result, Session, decode_doc};

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

#[derive(Clone)]
pub struct Client {
    pub(crate) http: reqwest::Client,
    pub(crate) cfg: ApiConfig,
    session: Arc<Mutex<Option<Session>>>,
}

impl Client {
    pub fn new(cfg: ApiConfig) -> Self {
        Self {
            http: reqwest::Client::new(),
            cfg,
            session: Arc::default(),
        }
    }

    pub fn session(&self) -> Option<Session> {
        self.session.lock().unwrap().clone()
    }

    pub fn set_session(&self, s: Session) {
        *self.session.lock().unwrap() = Some(s);
    }

    pub fn sign_out(&self) {
        *self.session.lock().unwrap() = None;
    }

    pub(crate) async fn token(&self) -> Result<String> {
        match self.session() {
            None => Err(Error::SessionExpired),
            Some(s) if s.needs_refresh(now_ms()) => Ok(self.refresh().await?.id_token),
            Some(s) => Ok(s.id_token),
        }
    }

    /// Sends with a fresh bearer token; on HTTP 401 refreshes once and retries once.
    async fn send_authed(&self, build: impl Fn() -> RequestBuilder) -> Result<Value> {
        let resp = build().bearer_auth(self.token().await?).send().await?;
        let resp = if resp.status() == StatusCode::UNAUTHORIZED {
            let token = self.refresh().await?.id_token;
            build().bearer_auth(token).send().await?
        } else {
            resp
        };
        Self::json_or_error(resp).await
    }

    pub(crate) async fn json_or_error(resp: Response) -> Result<Value> {
        let status = resp.status();
        let text = resp.text().await?;
        if !status.is_success() {
            // Google errors look like {"error": {"message", "details": [{"reason"}]}}; the reason
            // (e.g. API_KEY_ANDROID_APP_BLOCKED) is what tells us why. Fall back to the raw body.
            let message = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| {
                    let msg = v["error"]["message"].as_str()?;
                    let reason = v["error"]["details"]
                        .as_array()
                        .and_then(|d| d.iter().find_map(|x| x["reason"].as_str()));
                    Some(match reason {
                        Some(r) => format!("{msg} ({r})"),
                        None => msg.to_owned(),
                    })
                })
                .unwrap_or(text);
            return Err(Error::Server {
                status: status.as_u16(),
                message,
            });
        }
        serde_json::from_str(&text).map_err(|e| Error::Decode(e.to_string()))
    }

    pub(crate) async fn write_profile(&self, data: Value) -> Result<()> {
        let token = self.token().await?;
        let response = self
            .http
            .post(format!("{}/changeProfileInfo", self.cfg.functions_base))
            .bearer_auth(token)
            .json(&json!({"data":data}))
            .send()
            .await?;
        let reply: Value = unwrap_callable(Self::json_or_error(response).await?)?;
        if reply["success"] != true {
            return Err(Error::Decode("Profile update not confirmed".into()));
        }
        Ok(())
    }
    pub async fn call<Req: Serialize, Resp: DeserializeOwned>(
        &self,
        name: &str,
        req: &Req,
    ) -> Result<Resp> {
        let url = format!("{}/{name}", self.cfg.functions_base);
        let body = json!({"data": req});
        let v = self
            .send_authed(|| self.http.post(&url).json(&body))
            .await?;
        unwrap_callable(v)
    }

    pub(crate) async fn call_unauthed<Req: Serialize, Resp: DeserializeOwned>(
        &self,
        name: &str,
        req: &Req,
    ) -> Result<Resp> {
        let url = format!("{}/{name}", self.cfg.functions_base);
        let resp = self
            .http
            .post(url)
            .json(&json!({"data": req}))
            .send()
            .await?;
        unwrap_callable(Self::json_or_error(resp).await?)
    }

    /// Runs a structured query under `parent` (e.g. `history/{uid}`) and returns decoded documents.
    pub async fn run_query(
        &self,
        database: &str,
        parent: &str,
        query: Value,
    ) -> Result<Vec<Value>> {
        let url = format!(
            "{}/projects/{}/databases/{database}/documents/{parent}:runQuery",
            self.cfg.firestore_base, self.cfg.project_id
        );
        let v = self
            .send_authed(|| self.http.post(&url).json(&query))
            .await?;
        let rows = v
            .as_array()
            .ok_or_else(|| Error::Decode("runQuery: expected array".into()))?;
        Ok(rows
            .iter()
            .filter_map(|r| r.get("document"))
            .map(decode_doc)
            .collect())
    }
}

/// Callable envelope: value under top-level `data` (or `result`). Locket also reports
/// failures inside a 200 as `{status >= 400, errors: [..]}`.
pub(crate) fn unwrap_callable<T: DeserializeOwned>(mut v: Value) -> Result<T> {
    let inner = match v.get_mut("data") {
        Some(d) => d.take(),
        None => v
            .get_mut("result")
            .map(Value::take)
            .ok_or_else(|| Error::Decode("callable: no data/result".into()))?,
    };
    let status = inner.get("status").and_then(Value::as_u64).unwrap_or(0);
    let first_error = inner
        .get("errors")
        .and_then(Value::as_array)
        .and_then(|e| e.first());
    if status >= 400 || first_error.is_some() {
        let message = first_error
            .map(|e| e.as_str().map_or_else(|| e.to_string(), str::to_owned))
            .unwrap_or_else(|| "Unknown cloud function error".into());
        return Err(Error::Server {
            status: status as u16,
            message,
        });
    }
    serde_json::from_value(inner).map_err(|e| Error::Decode(e.to_string()))
}
