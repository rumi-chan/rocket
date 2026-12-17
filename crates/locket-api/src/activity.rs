use crate::{Client, Error, Result};
use serde_json::{Value, json};
impl Client {
    pub async fn moment_views(&self, id: &str, updated_ms: Option<i64>) -> Result<Value> {
        let mut data = json!({"moment_uid":id});
        // Android uses query dataUpdatedAt here, not the last viewer's timestamp.
        if let Some(ms) = updated_ms {
            data["end_before"] = json!({"_seconds":ms.div_euclid(1000),"_nanoseconds":ms.rem_euclid(1000)*1_000_000});
        }
        self.call("getMomentViews", &data).await
    }
    pub async fn moment_reactions(&self, id: &str) -> Result<Vec<Value>> {
        if id.is_empty() || id.contains(['/', '?', '#']) || id == ".." {
            return Err(Error::Decode("Invalid moment ID".into()));
        }
        self.run_query(
            "(default)",
            &format!("moments/{id}"),
            json!({"structuredQuery":{"from":[{"collectionId":"reactions"}]}}),
        )
        .await
    }
}
