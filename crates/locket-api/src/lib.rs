//! Unofficial client for the Locket API. Not affiliated with Locket Labs.

mod activity;
mod auth;
mod client;
mod endpoints;
mod error;
mod firestore;
mod model;
pub mod upload;

pub use auth::Session;
pub use client::Client;

pub use error::{Error, Result};
pub use firestore::{Cursor, decode_doc, decode_value, ordered_query, timestamp_ms};
pub use model::{Conversation, Friend, LatestMoment, Message, Moment, User};

/// Where to send requests. `api_key` and `project_id` are supplied by the caller.
#[derive(Clone, Debug)]
pub struct ApiConfig {
    pub api_key: String,
    pub project_id: String,
    pub functions_base: String,
    pub identity_base: String,
    pub securetoken_base: String,
    pub firestore_base: String,
    /// Sent as `X-Ios-Bundle-Identifier` on Identity Toolkit / Secure Token calls when the key is iOS-restricted.
    pub ios_bundle_id: Option<String>,
}

impl ApiConfig {
    pub fn new(api_key: impl Into<String>, project_id: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            project_id: project_id.into(),
            functions_base: "https://api.locketcamera.com".into(),
            identity_base: "https://www.googleapis.com/identitytoolkit/v3/relyingparty".into(),
            securetoken_base: "https://securetoken.googleapis.com/v1".into(),
            firestore_base: "https://firestore.googleapis.com/v1".into(),
            ios_bundle_id: None,
        }
    }
}

pub mod profile;
