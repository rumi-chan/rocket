//! Keep build-time Firebase defaults out of the settings saved by the UI.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Config {
    pub api_key: String,
    pub project_id: String,
    /// Needed only with an iOS-restricted key; empty = not sent.
    pub ios_bundle_id: String,
    pub feed_secs: u64,
    pub convs_idle_secs: u64,
    pub convs_open_secs: u64,
    pub messages_secs: u64,
    pub backoff_max_secs: u64,
    pub language: crate::i18n::Language,
    pub stealth: bool,
    pub autostart: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            project_id: String::new(),
            ios_bundle_id: String::new(),
            feed_secs: 30,
            convs_idle_secs: 60,
            convs_open_secs: 10,
            messages_secs: 3,
            backoff_max_secs: 600,
            language: Default::default(),
            stealth: false,
            autostart: false,
        }
    }
}

pub fn data_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    let base = dirs::data_local_dir().expect("user Application Support directory");
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA").map_or_else(|| PathBuf::from("."), PathBuf::from);
    let dir = base.join("Rocket");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

impl Config {
    pub fn for_worker(&self) -> Option<Self> {
        self.resolve_firebase(
            option_env!("ROCKET_FIREBASE_API_KEY").unwrap_or_default(),
            option_env!("ROCKET_FIREBASE_PROJECT_ID").unwrap_or_default(),
            option_env!("ROCKET_FIREBASE_IOS_BUNDLE_ID").unwrap_or_default(),
        )
    }

    // Treat the settings as a single profile. Never mix a partial override
    // with a different project's key or bundle identifier.
    fn resolve_firebase(&self, key: &str, project: &str, bundle: &str) -> Option<Self> {
        let mut cfg = self.clone();
        if cfg.api_key.trim().is_empty() || cfg.project_id.trim().is_empty() {
            if key.trim().is_empty() || project.trim().is_empty() {
                return None;
            }
            cfg.api_key = key.trim().into();
            cfg.project_id = project.trim().into();
            cfg.ios_bundle_id = bundle.trim().into();
        }
        Some(cfg)
    }

    fn path() -> PathBuf {
        data_dir().join("config.toml")
    }

    /// Missing file → writes a sample (empty `api_key`) and returns defaults.
    /// Unparseable file → defaults, file left alone so the user can fix it.
    pub fn load() -> Config {
        match std::fs::read_to_string(Self::path()) {
            Ok(s) => toml::from_str(&s).unwrap_or_default(),
            Err(_) => {
                let c = Config::default();
                c.save();
                c
            }
        }
    }

    pub fn save(&self) {
        if let Ok(s) = toml::to_string(self) {
            let _ = std::fs::write(Self::path(), s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_profile_is_only_used_by_worker() {
        for raw in ["", "api_key = ''", "project_id = 'old'"] {
            let cfg: Config = toml::from_str(raw).unwrap();
            let saved = toml::to_string(&cfg).unwrap();
            let worker = cfg.resolve_firebase("key", "project", "bundle").unwrap();
            assert_eq!(worker.api_key, "key");
            assert_eq!(worker.project_id, "project");
            assert_eq!(worker.ios_bundle_id, "bundle");
            assert_eq!(toml::to_string(&cfg).unwrap(), saved);
            assert!(cfg.resolve_firebase("", "project", "").is_none());
            assert!(cfg.resolve_firebase("key", " ", "").is_none());
        }
    }

    #[test]
    fn complete_local_profile_wins_as_a_unit() {
        let cfg: Config = toml::from_str("api_key='local'\nproject_id='custom'").unwrap();
        let worker = cfg.resolve_firebase("key", "project", "bundle").unwrap();
        assert_eq!(worker.api_key, "local");
        assert_eq!(worker.project_id, "custom");
        assert!(worker.ios_bundle_id.is_empty());
    }

    #[test]
    fn language_round_trip() {
        for (code, language) in [
            ("en", crate::i18n::Language::En),
            ("vi", crate::i18n::Language::Vi),
        ] {
            let config: Config =
                toml::from_str(&format!("language = '{code}'\napi_key = 'k'")).unwrap();
            let saved = toml::to_string(&config).unwrap();
            let loaded: Config = toml::from_str(&saved).unwrap();
            assert_eq!(loaded.language, language);
            assert_eq!(loaded.api_key, "k");
        }
    }

    #[test]
    fn partial_toml_gets_defaults() {
        let c: Config = toml::from_str("api_key = \"k\"").unwrap();
        assert_eq!(c.api_key, "k");
        assert_eq!(c.feed_secs, 30);
        assert_eq!(c.messages_secs, 3);
        assert!(!c.stealth);
        assert_eq!(c.language, crate::i18n::Language::En);
        assert!(c.ios_bundle_id.is_empty());
    }
}
