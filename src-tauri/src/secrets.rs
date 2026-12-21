// Translation API keys (DeepL, Gemini, DeepSeek, custom): kept in the system
// keychain (Windows Credential Manager, macOS Keychain, Secret Service on Linux),
// never sent to the page, never put in backups or phone sync.
//
// The Electron app kept keys encrypted with Chromium's safeStorage under
// `<name>_enc`. Those rows are left alone (so going back to the Electron build
// still works) but this build can't read them: the user enters the key again.

use crate::db;
use rusqlite::Connection;

pub const NAMES: [(&str, &str); 4] = [
    ("deepl", "deepl_api_key"),
    ("gemini", "gemini_api_key"),
    ("deepseek", "deepseek_api_key"),
    ("custom", "custom_api_key"),
];

pub fn name_for(provider: &str) -> Option<&'static str> {
    NAMES.iter().find(|(p, _)| *p == provider).map(|(_, n)| *n)
}

const SERVICE: &str = "LinguaReader";
/// Marks that a key is in the keychain, so startup never has to ask the keychain.
fn marker(name: &str) -> String {
    format!("{name}_keychain")
}

fn entry(name: &str) -> Option<keyring::Entry> {
    keyring::Entry::new(SERVICE, name).ok()
}

pub fn get(db: &Connection, name: &str) -> Option<String> {
    if db::setting(db, &marker(name)).is_some() {
        if let Some(Ok(v)) = entry(name).map(|e| e.get_password()) {
            return Some(v);
        }
    }
    db::setting(db, name).filter(|v| !v.is_empty())
}

pub fn set(db: &Connection, name: &str, key: &str) -> Result<(), String> {
    let mut in_keychain = false;
    if !key.is_empty() {
        if let Some(e) = entry(name) {
            match e.set_password(key) {
                Ok(()) => in_keychain = true,
                // No keychain (e.g. Linux without Secret Service): keep the key usable,
                // stored like the Electron app does on such systems.
                Err(err) => log::warn!("[secrets] Could not use the keychain for {name}: {err}"),
            }
        }
    } else if let Some(e) = entry(name) {
        let _ = e.delete_credential();
    }
    let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM user_settings WHERE key IN (?, ?, ?)", [name, &format!("{name}_enc"), &marker(name)])
        .map_err(|e| e.to_string())?;
    if !key.is_empty() {
        if in_keychain {
            db::set_setting(&tx, &marker(name), "1").map_err(|e| e.to_string())?;
        } else {
            db::set_setting(&tx, name, key).map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())
}

/// Whether a key is saved, and its last 4 characters (never the key itself).
pub fn status(db: &Connection, name: &str) -> serde_json::Value {
    match get(db, name) {
        Some(k) => {
            let k = k.strip_suffix(":fx").unwrap_or(&k);
            let hint: String = k.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
            serde_json::json!({ "saved": true, "hint": hint })
        }
        None => serde_json::json!({ "saved": false, "hint": "" }),
    }
}

/// API keys are printable ASCII without spaces; allow some slack in length.
pub fn plausible_api_key(key: &str) -> bool {
    key.len() <= 256 && key.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

/// A DeepL key is a UUID with an optional ":fx" suffix; allow some slack.
pub fn plausible_deepl_key(key: &str) -> bool {
    key.len() <= 128 && key.bytes().all(|b| b.is_ascii_alphanumeric() || b":_-".contains(&b))
}

/// Settings that may go into a backup or phone sync, and come back from one.
#[allow(dead_code)] // used once backup import/export is ported
pub const PORTABLE_SETTINGS: [&str; 2] = ["target_language", "theme"];
/// Settings the page may read and write through get-setting/set-setting.
pub const RENDERER_SETTINGS: [&str; 2] = ["target_language", "theme"];
