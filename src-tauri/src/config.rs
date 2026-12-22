//! What the cockpit keeps on disk: the prompts, and which Claude session belongs to which ticket.
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const DEFAULT_CONFIG: &str = r#"# Prompts sent to Claude when a ticket starts. {number} is replaced by the ticket number.
# Restart Cockpit after a change.

# One of your tickets.
prompt_dev = "Đọc ticket owork-oci/owork#{number} cùng toàn bộ bình luận. Nhánh của ticket đã được checkout trong dev container. Tóm tắt yêu cầu, rồi trình bày thiết kế ngắn và chờ tôi duyệt trước khi code."

# One of your tickets, in "To check KO".
prompt_ko = "Ticket owork-oci/owork#{number} bị QA báo KO. Đọc ticket và các bình luận, tập trung vào phần KO mới nhất. Nhánh đã được checkout trong dev container. Nêu nguyên nhân và cách sửa, rồi chờ tôi duyệt trước khi code."

# Someone else's ticket, or a ticket in "Pair review".
prompt_review = "Dùng skill review-owork-change để review đầy đủ ticket owork-oci/owork#{number}. Nhánh đã được checkout trong dev container. Báo kết quả ở đây, chưa đăng gì lên GitHub."
"#;

#[derive(Clone, Debug, Deserialize)]
pub struct Config {
    pub prompt_dev: String,
    pub prompt_ko: String,
    pub prompt_review: String,
}

impl Default for Config {
    fn default() -> Self {
        toml::from_str(DEFAULT_CONFIG).expect("the default config is valid")
    }
}

/// Reads `config.toml`, creating it with the defaults the first time. A broken file is never overwritten.
pub fn load_config(dir: &Path) -> Result<Config, String> {
    let file = dir.join("config.toml");
    let explain = |e: String| format!("{}: {e}", file.display());
    if !file.exists() {
        fs::create_dir_all(dir).map_err(|e| explain(e.to_string()))?;
        fs::write(&file, DEFAULT_CONFIG).map_err(|e| explain(e.to_string()))?;
    }
    let text = fs::read_to_string(&file).map_err(|e| explain(e.to_string()))?;
    toml::from_str(&text).map_err(|e| explain(e.to_string()))
}

/// `sessions.json`: ticket number → Claude session id.
pub struct SessionStore {
    file: PathBuf,
    ids: Mutex<BTreeMap<u32, String>>,
}

impl SessionStore {
    pub fn open(dir: &Path) -> Self {
        let file = dir.join("sessions.json");
        let ids = match fs::read_to_string(&file) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|_| {
                // Kept aside rather than overwritten.
                let _ = fs::rename(&file, file.with_extension("json.bad"));
                BTreeMap::new()
            }),
            Err(_) => BTreeMap::new(),
        };
        SessionStore { file, ids: Mutex::new(ids) }
    }

    pub fn get(&self, number: u32) -> Option<String> {
        self.ids.lock().unwrap().get(&number).cloned()
    }

    pub fn set(&self, number: u32, id: &str) -> Result<(), String> {
        let mut ids = self.ids.lock().unwrap();
        ids.insert(number, id.to_string());
        let write = || -> std::io::Result<()> {
            fs::create_dir_all(self.file.parent().expect("file has a folder"))?;
            let tmp = self.file.with_extension("json.tmp");
            fs::write(&tmp, serde_json::to_string_pretty(&*ids)?)?;
            fs::rename(tmp, &self.file)
        };
        write().map_err(|e| format!("{}: {e}", self.file.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_created_with_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let config = load_config(&dir.path().join("new")).unwrap();
        assert!(config.prompt_dev.contains("owork-oci/owork#{number}"));
        assert!(config.prompt_ko.contains("KO"));
        assert!(config.prompt_review.contains("review-owork-change"));
        assert!(dir.path().join("new/config.toml").exists());
    }

    #[test]
    fn broken_config_reports_path() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        fs::write(&file, "prompt_dev = ").unwrap();
        let error = load_config(dir.path()).unwrap_err();
        assert!(error.contains(&file.display().to_string()));
        assert_eq!(fs::read_to_string(&file).unwrap(), "prompt_dev = ");
    }

    #[test]
    fn session_store_survives_reopen() {
        let dir = tempfile::tempdir().unwrap();
        SessionStore::open(dir.path()).set(6202, "abc").unwrap();
        let store = SessionStore::open(dir.path());
        assert_eq!(store.get(6202).as_deref(), Some("abc"));
        assert_eq!(store.get(620), None);
    }

    #[test]
    fn broken_session_file_is_kept_aside() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("sessions.json"), "{oops").unwrap();
        SessionStore::open(dir.path()).set(1, "x").unwrap();
        assert_eq!(fs::read_to_string(dir.path().join("sessions.json.bad")).unwrap(), "{oops");
    }
}
