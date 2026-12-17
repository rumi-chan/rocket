//! Refresh token in Windows Credential Manager or macOS Keychain (service "Rocket", user = uid). Never on disk.

use keyring::Entry;

use crate::log;

const SERVICE: &str = "Rocket";

pub fn save_refresh(uid: &str, token: &str) {
    if Entry::new(SERVICE, uid)
        .and_then(|e| e.set_password(token))
        .is_err()
    {
        log::line("keyring: could not save refresh token");
    }
}

pub fn load_refresh(uid: &str) -> Option<String> {
    Entry::new(SERVICE, uid).ok()?.get_password().ok()
}

pub fn clear(uid: &str) {
    if let Ok(e) = Entry::new(SERVICE, uid) {
        let _ = e.delete_credential();
    }
}
