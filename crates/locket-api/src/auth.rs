//! Firebase Identity Toolkit (v3 REST) sign-in and Secure Token refresh.

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::client::{Client, now_ms};
use crate::{Error, Result};

const REFRESH_MARGIN_MS: i64 = 5 * 60 * 1000;

#[derive(Clone, Serialize, Deserialize)]
pub struct Session {
    pub uid: String,
    pub id_token: String,
    pub refresh_token: String,
    pub expires_at_ms: i64,
}

// Never print tokens, even in debug output.
impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("uid", &self.uid)
            .field("expires_at_ms", &self.expires_at_ms)
            .finish_non_exhaustive()
    }
}

impl Session {
    pub fn needs_refresh(&self, now_ms: i64) -> bool {
        now_ms + REFRESH_MARGIN_MS >= self.expires_at_ms
    }
}

/// `expiresIn` / `expires_in` come as a string of seconds; accept a number too.
fn expiry(v: &Value) -> Result<i64> {
    let secs = v
        .as_str()
        .and_then(|s| s.parse().ok())
        .or_else(|| v.as_i64())
        .ok_or_else(|| Error::Decode("missing token expiry".into()))?;
    Ok(now_ms() + secs * 1000)
}

fn str_field(v: &Value, key: &str) -> Result<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| Error::Decode(format!("missing `{key}`")))
}

/// `user_id` claim of a Firebase ID token. The signature is not checked: we only
/// read our own token to learn our uid.
fn uid_from_jwt(token: &str) -> Result<String> {
    let payload = token
        .split('.')
        .nth(1)
        .ok_or_else(|| Error::Decode("malformed id token".into()))?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .map_err(|_| Error::Decode("malformed id token".into()))?;
    let claims: Value =
        serde_json::from_slice(&bytes).map_err(|_| Error::Decode("malformed id token".into()))?;
    str_field(&claims, "user_id")
}

impl Client {
    pub async fn sign_in_email(&self, email: &str, password: &str) -> Result<Session> {
        let body = json!({"email": email, "password": password, "returnSecureToken": true});
        let r = self.post_identity("verifyPassword", &body).await?;
        let s = Session {
            uid: str_field(&r, "localId")?,
            id_token: str_field(&r, "idToken")?,
            refresh_token: str_field(&r, "refreshToken")?,
            expires_at_ms: expiry(&r["expiresIn"])?,
        };
        self.set_session(s.clone());
        Ok(s)
    }

    pub async fn sign_in_phone(&self, phone: &str, password: &str) -> Result<Session> {
        let r: Value = self
            .call_unauthed(
                "signInWithPhonePassword",
                &json!({"phone": phone, "password": password}),
            )
            .await?;
        let token = str_field(&r, "token")?;
        let r = self
            .post_identity(
                "verifyCustomToken",
                &json!({"token": token, "returnSecureToken": true}),
            )
            .await?;
        let id_token = str_field(&r, "idToken")?;
        let s = Session {
            uid: uid_from_jwt(&id_token)?,
            id_token,
            refresh_token: str_field(&r, "refreshToken")?,
            expires_at_ms: expiry(&r["expiresIn"])?,
        };
        self.set_session(s.clone());
        Ok(s)
    }

    /// Resume from a stored refresh token; the first request refreshes.
    pub fn restore(&self, uid: String, refresh_token: String) {
        self.set_session(Session {
            uid,
            id_token: String::new(),
            refresh_token,
            expires_at_ms: 0,
        });
    }

    pub(crate) async fn refresh(&self) -> Result<Session> {
        let old = self.session().ok_or(Error::SessionExpired)?;
        let url = format!("{}/token", self.cfg.securetoken_base);
        let resp = self
            .keyed(url)
            .json(&json!({"grantType": "refresh_token", "refreshToken": old.refresh_token}))
            .send()
            .await?;
        if matches!(resp.status().as_u16(), 400 | 401 | 403) {
            return Err(Error::SessionExpired);
        }
        let r = Self::json_or_error(resp).await?;
        let s = Session {
            uid: r
                .get("user_id")
                .and_then(Value::as_str)
                .map_or(old.uid, str::to_owned),
            id_token: str_field(&r, "access_token")?,
            refresh_token: r
                .get("refresh_token")
                .and_then(Value::as_str)
                .map_or(old.refresh_token, str::to_owned),
            expires_at_ms: expiry(&r["expires_in"])?,
        };
        self.set_session(s.clone());
        Ok(s)
    }

    async fn post_identity(&self, path: &str, body: &Value) -> Result<Value> {
        let url = format!("{}/{path}", self.cfg.identity_base);
        let resp = self.keyed(url).json(body).send().await?;
        Self::json_or_error(resp).await
    }

    /// POST to a Google endpoint authenticated by the API key (plus bundle ID for iOS keys).
    fn keyed(&self, url: String) -> reqwest::RequestBuilder {
        let req = self.http.post(url).query(&[("key", &self.cfg.api_key)]);
        match &self.cfg.ios_bundle_id {
            Some(b) => req.header("X-Ios-Bundle-Identifier", b),
            None => req,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needs_refresh_within_five_minutes() {
        let s = Session {
            uid: "u".into(),
            id_token: "".into(),
            refresh_token: "".into(),
            expires_at_ms: 1_000_000,
        };
        assert!(s.needs_refresh(1_000_000 - 299_000));
        assert!(!s.needs_refresh(1_000_000 - 301_000));
    }

    #[test]
    fn debug_hides_tokens() {
        let s = Session {
            uid: "u".into(),
            id_token: "SECRET1".into(),
            refresh_token: "SECRET2".into(),
            expires_at_ms: 0,
        };
        assert!(!format!("{s:?}").contains("SECRET"));
    }
}
