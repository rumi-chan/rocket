use crate::{Client, Result};
use serde_json::json;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileField {
    Name,
    Username,
    Avatar,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    Verified,
    Unverified,
    Blocked,
}
impl Capability {
    pub fn allows_save(self) -> bool {
        self == Self::Verified
    }
}
pub fn capability(field: ProfileField) -> Capability {
    match field {
        ProfileField::Name => Capability::Verified,
        ProfileField::Username => Capability::Blocked,
        _ => Capability::Unverified,
    }
}
pub fn valid_name(first: &str, last: &str) -> bool {
    !first.trim().is_empty() && !last.trim().is_empty()
}
impl Client {
    pub async fn change_name(&self, first: &str, last: &str) -> Result<()> {
        if !valid_name(first, last) {
            return Err(crate::Error::Decode("Missing profile name".into()));
        }
        self.write_profile(json!({"first_name":first.trim(),"last_name":last.trim()}))
            .await
    }
}
