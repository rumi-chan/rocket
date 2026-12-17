//! Photo-only flow from research/android/media-upload.md. Never replay a write.
use crate::{
    Client,
    client::{now_ms, unwrap_callable},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::{Url, redirect::Policy};
use serde_json::{Value, json};
#[cfg(test)]
mod tests;

const STORAGE: &str = "https://firebasestorage.googleapis.com/v0/b/locket-img/o";

pub struct Photo {
    pub jpeg: Vec<u8>,
    pub gallery: bool,
    pub caption: String,
    pub recipients: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub enum Failure {
    Upload,
    Rejected,
    Unknown,
}

fn digest(bytes: &[u8], timestamp: Option<i64>) -> String {
    let mut input = STANDARD.encode(bytes);
    if let Some(ms) = timestamp {
        input.push_str(&format!("_{ms}"));
    }
    format!("{:x}", md5::compute(input))
}

impl Client {
    pub async fn post_photo(&self, photo: Photo, active: impl Fn() -> bool) -> Result<(), Failure> {
        self.publish(STORAGE, photo, active).await
    }

    async fn publish(
        &self,
        base: &str,
        photo: Photo,
        active: impl Fn() -> bool,
    ) -> Result<(), Failure> {
        use Failure::*;
        if !active()
            || photo.jpeg.is_empty()
            || photo.recipients.is_empty()
            || photo.recipients.iter().any(|s| s.trim().is_empty())
        {
            return Err(Upload);
        }
        let token = self.token().await.map_err(|_| Upload)?;
        let uid = self.session().ok_or(Upload)?.uid;
        if uid.is_empty() || uid.contains('/') {
            return Err(Upload);
        }
        let name = format!(
            "users/{uid}/moments/thumbnails/{}.jpg",
            uuid::Uuid::new_v4().simple()
        );
        let md5 = digest(&photo.jpeg, photo.gallery.then(now_ms));
        let http = reqwest::Client::builder()
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .build()
            .map_err(|_| Upload)?;
        let auth = format!("Firebase {token}");
        if !active() {
            return Err(Upload);
        }
        let start=http.post(base).query(&[("name",&*name),("uploadType","resumable")])
            .header("Authorization",&auth)
            .header("X-Goog-Upload-Protocol","resumable")
            .header("X-Goog-Upload-Command","start")
            .header("X-Goog-Upload-Header-Content-Type","image/jpeg")
            .json(&json!({"name":name,"contentType":"image/jpeg","cacheControl":"public, max-age=604800"}))
            .send().await.map_err(|_|Upload)?;
        if !start.status().is_success() {
            return Err(Upload);
        }
        let session = start
            .headers()
            .get("X-Goog-Upload-URL")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| Url::parse(s).ok())
            .ok_or(Upload)?;
        let mut object = Url::parse(base).map_err(|_| Upload)?;
        if session.origin() != object.origin() || !active() {
            return Err(Upload);
        }
        object.path_segments_mut().map_err(|_| Upload)?.push(&name);
        let finish = http
            .post(session)
            .header("Authorization", &auth)
            .header("X-Goog-Upload-Protocol", "resumable")
            .header("X-Goog-Upload-Command", "upload, finalize")
            .header("X-Goog-Upload-Offset", "0")
            .header("Content-Type", "application/octet-stream")
            .body(photo.jpeg)
            .send()
            .await
            .map_err(|_| Upload)?;
        if !finish.status().is_success() || !active() {
            return Err(Upload);
        }
        let mut meta = finish.json::<Value>().await.unwrap_or_default();
        if !meta["downloadTokens"].is_string() {
            meta = http
                .get(object.clone())
                .header("Authorization", &auth)
                .send()
                .await
                .map_err(|_| Upload)?
                .error_for_status()
                .map_err(|_| Upload)?
                .json()
                .await
                .map_err(|_| Upload)?;
        }
        if meta["name"] != name {
            return Err(Upload);
        }
        let key = meta["downloadTokens"]
            .as_str()
            .and_then(|s| s.split(',').next())
            .filter(|s| !s.is_empty())
            .ok_or(Upload)?;
        object
            .query_pairs_mut()
            .append_pair("alt", "media")
            .append_pair("token", key);
        let data = json!({"thumbnail_url":object.as_str(),"md5":md5,"overlays":[],"caption":photo.caption.trim(),"recipients":photo.recipients});
        if !active() {
            return Err(Upload);
        }
        let response = http
            .post(format!("{}/postMomentV2", self.cfg.functions_base))
            .bearer_auth(token)
            .json(&json!({"data":data}))
            .send()
            .await
            .map_err(|_| Unknown)?;
        if response.status().is_client_error() {
            return Err(Rejected);
        }
        let body = Self::json_or_error(response).await.map_err(|_| Unknown)?;
        let reply: Value = unwrap_callable(body).map_err(|e| match e {
            crate::Error::Server { .. } => Rejected,
            _ => Unknown,
        })?;
        match reply["status"].as_u64() {
            Some(200..=299)
                if reply["success"] != false
                    && reply["data"]["success"] != false
                    && !reply["data"]["status"].as_u64().is_some_and(|n| n >= 400) =>
            {
                Ok(())
            }
            Some(400..) | Some(200..=299) => Err(Rejected),
            _ => Err(Unknown),
        }
    }
}
