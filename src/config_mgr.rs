use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

pub const OFFICIAL_BASALT_REPO: &str = "https://github.com/jesdga95/basalt.git";

fn default_git_repo_url() -> String {
    OFFICIAL_BASALT_REPO.to_string()
}

fn default_git_branch() -> String {
    "main".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiPrefs {
    pub basalt_root: String,
    pub server_url: String,
    pub open_visible_console: bool,
    pub stop_on_exit: bool,
    pub hf_token: String,
    pub build_models: String,
    #[serde(default = "default_git_repo_url")]
    pub git_repo_url: String,
    #[serde(default = "default_git_branch")]
    pub git_branch: String,
}

impl Default for UiPrefs {
    fn default() -> Self {
        let root = detect_default_basalt_root();
        Self {
            basalt_root: root.display().to_string(),
            server_url: "http://127.0.0.1:8080".to_string(),
            open_visible_console: false,
            stop_on_exit: true,
            hf_token: String::new(),
            build_models: "qwen4exp;qwen35moe".to_string(),
            git_repo_url: default_git_repo_url(),
            git_branch: default_git_branch(),
        }
    }
}

pub fn detect_default_basalt_root() -> PathBuf {
    let engine_bin = if cfg!(windows) { "basalt.exe" } else { "basalt" };
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().skip(1) {
            if ancestor.join("basalt_config.json").exists() || ancestor.join("bin").join(engine_bin).exists() {
                return ancestor.to_path_buf();
            }
        }
        if let Some(parent) = exe.parent() {
            return parent.to_path_buf();
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

pub fn prefs_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            return dir.join("basalt-ui-prefs.json");
        }
    }
    PathBuf::from("basalt-ui-prefs.json")
}

pub fn load_prefs() -> UiPrefs {
    let p = prefs_path();
    fs::read_to_string(&p)
        .ok()
        .and_then(|s| serde_json::from_str::<UiPrefs>(&s).ok())
        .unwrap_or_default()
}

pub fn save_prefs(prefs: &UiPrefs) {
    if let Ok(s) = serde_json::to_string_pretty(prefs) {
        let _ = fs::write(prefs_path(), s);
    }
}

#[derive(Debug, Clone)]
pub struct BackupEntry {
    pub name: String,
    pub path: PathBuf,
    pub size_bytes: u64,
}

pub fn load_basalt_config_raw(root: &Path) -> Result<String, String> {
    let path = root.join("basalt_config.json");
    fs::read_to_string(&path).map_err(|e| format!("Cannot read {}: {e}", path.display()))
}

pub fn save_basalt_config_raw(root: &Path, raw_json: &str) -> Result<Value, String> {
    let parsed: Value = serde_json::from_str(raw_json).map_err(|e| format!("Invalid JSON: {e}"))?;
    let pretty = serde_json::to_string_pretty(&parsed).map_err(|e| e.to_string())?;
    let path = root.join("basalt_config.json");
    fs::write(&path, pretty + "\n").map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    Ok(parsed)
}

pub fn list_backups(root: &Path) -> Vec<BackupEntry> {
    let dir = root.join("backups");
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(&dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) == Some("json") {
                out.push(BackupEntry {
                    name: e.file_name().to_string_lossy().to_string(),
                    size_bytes: e.metadata().map(|m| m.len()).unwrap_or(0),
                    path: p,
                });
            }
        }
    }
    out.sort_by(|a, b| b.name.cmp(&a.name));
    out
}

/// Creates a timestamped backup snapshot of `basalt_config.json` (plus optional companion configs if requested).
pub fn create_backup(root: &Path, label: &str, include_companions: bool) -> Result<PathBuf, String> {
    let dir = root.join("backups");
    fs::create_dir_all(&dir).map_err(|e| format!("Cannot create backups dir: {e}"))?;

    let raw = load_basalt_config_raw(root)?;
    let basalt_cfg: Value = serde_json::from_str(&raw).map_err(|e| format!("Current basalt_config.json invalid: {e}"))?;

    let slug: String = label
        .trim()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    let ts = Local::now().format("%Y%m%d-%H%M%S");
    let filename = if slug.is_empty() {
        format!("basalt-backup-{ts}.json")
    } else {
        format!("basalt-backup-{ts}-{slug}.json")
    };
    let dest = dir.join(filename);

    if !include_companions {
        let pretty = serde_json::to_string_pretty(&basalt_cfg).map_err(|e| e.to_string())?;
        fs::write(&dest, pretty + "\n").map_err(|e| e.to_string())?;
        return Ok(dest);
    }

    let mut bundle = Map::new();
    bundle.insert("backup_format".into(), json!("basalt-ui-bundle-v1"));
    bundle.insert("created_at".into(), json!(Local::now().to_rfc3339()));
    bundle.insert("label".into(), json!(label.trim()));
    bundle.insert("basalt_config".into(), basalt_cfg);

    let mut companions = Map::new();
    for (key, path) in companion_config_paths() {
        if let Ok(txt) = fs::read_to_string(&path) {
            companions.insert(key.to_string(), json!({ "path": path.display().to_string(), "content": txt }));
        }
    }
    bundle.insert("companions".into(), Value::Object(companions));

    let pretty = serde_json::to_string_pretty(&Value::Object(bundle)).map_err(|e| e.to_string())?;
    fs::write(&dest, pretty + "\n").map_err(|e| e.to_string())?;
    Ok(dest)
}

/// Restores either a raw `basalt_config.json` or a `basalt-ui-bundle-v1` backup file.
pub fn restore_backup(root: &Path, backup_path: &Path, restore_companions: bool) -> Result<String, String> {
    let txt = fs::read_to_string(backup_path).map_err(|e| format!("Read backup failed: {e}"))?;
    let val: Value = serde_json::from_str(&txt).map_err(|e| format!("Invalid backup JSON: {e}"))?;

    // Auto-backup current config before overwriting
    let _ = create_backup(root, "pre-restore", false);

    if val.get("backup_format").and_then(|v| v.as_str()) == Some("basalt-ui-bundle-v1") {
        let cfg = val
            .get("basalt_config")
            .ok_or_else(|| "Bundle missing basalt_config".to_string())?;
        let pretty = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
        fs::write(root.join("basalt_config.json"), pretty + "\n").map_err(|e| e.to_string())?;

        let mut restored_extra = 0usize;
        if restore_companions {
            if let Some(comp) = val.get("companions").and_then(|v| v.as_object()) {
                for (_k, entry) in comp {
                    if let (Some(p), Some(content)) = (
                        entry.get("path").and_then(|v| v.as_str()),
                        entry.get("content").and_then(|v| v.as_str()),
                    ) {
                        let path = Path::new(p);
                        if let Some(parent) = path.parent() {
                            let _ = fs::create_dir_all(parent);
                        }
                        if fs::write(path, content).is_ok() {
                            restored_extra += 1;
                        }
                    }
                }
            }
        }
        Ok(format!(
            "Restored basalt_config.json{}",
            if restored_extra > 0 { format!(" + {restored_extra} companion config(s)") } else { String::new() }
        ))
    } else {
        // Direct basalt_config.json file
        if val.get("models").is_none() {
            return Err("JSON file does not look like a basalt_config.json (missing 'models').".into());
        }
        let pretty = serde_json::to_string_pretty(&val).map_err(|e| e.to_string())?;
        fs::write(root.join("basalt_config.json"), pretty + "\n").map_err(|e| e.to_string())?;
        Ok("Restored basalt_config.json".to_string())
    }
}

fn companion_config_paths() -> Vec<(&'static str, PathBuf)> {
    let mut out = Vec::new();
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        out.push(("hermes_config", PathBuf::from(&local).join("hermes").join("config.yaml")));
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        out.push(("zed_settings", PathBuf::from(&appdata).join("Zed").join("settings.json")));
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        out.push(("opencode_config", PathBuf::from(&profile).join(".config").join("opencode").join("opencode.jsonc")));
    }
    out
}

/// Adds a downloaded `.basalt` file into `basalt_config.json` with smart defaults (35B vs 125B NVMe offload).
pub fn install_model_into_config(
    root: &Path,
    filename: &str,
    alias: &str,
    max_context: u64,
    max_running: u64,
    kv: &str,
    ple_io: &str,
    resident_budget_gib: Option<u64>,
) -> Result<String, String> {
    let raw = load_basalt_config_raw(root)?;
    let mut cfg: Value = serde_json::from_str(&raw).map_err(|e| format!("Invalid basalt_config.json: {e}"))?;

    let models = cfg
        .get_mut("models")
        .and_then(|m| m.as_array_mut())
        .ok_or_else(|| "basalt_config.json missing 'models' array".to_string())?;

    let rel_model = format!("models/{filename}");
    let safe_slug: String = alias
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect();

    let mut entry = Map::new();
    entry.insert("model".into(), json!(rel_model));
    entry.insert("alias".into(), json!(alias));
    entry.insert("gpu".into(), json!("0"));
    entry.insert("max-context".into(), json!(max_context));
    entry.insert("max-running".into(), json!(max_running));
    entry.insert("kv".into(), json!(kv));
    entry.insert("ple-io".into(), json!(ple_io));
    if let Some(gb) = resident_budget_gib {
        if gb > 0 {
            entry.insert("resident-budget-gib".into(), json!(gb));
            entry.insert("prefill-cpu-share".into(), json!(0.55));
            entry.insert("vram-reserve-mib".into(), json!(1024));
            entry.insert("conversation-cache-disk-mib".into(), json!(0));
        }
    }
    entry.insert("vision".into(), json!("dynamic"));
    entry.insert("fit-max-tokens".into(), json!(true));
    entry.insert("reasoning-effort".into(), json!("high"));
    entry.insert("expert-profile-save".into(), json!(format!("profiles/{safe_slug}.prof")));
    entry.insert("conversation-cache-dir".into(), json!(format!("cache/conversations-{safe_slug}")));

    // Replace existing entry with same alias or model path, else append
    if let Some(existing) = models.iter_mut().find(|m| {
        m.get("alias").and_then(|v| v.as_str()) == Some(alias)
            || m.get("model").and_then(|v| v.as_str()) == Some(rel_model.as_str())
    }) {
        *existing = Value::Object(entry);
    } else {
        models.push(Value::Object(entry));
    }

    let _ = create_backup(root, "auto-before-install", false);
    let pretty = serde_json::to_string_pretty(&cfg).map_err(|e| e.to_string())? + "\n";
    fs::write(root.join("basalt_config.json"), &pretty).map_err(|e| e.to_string())?;
    Ok(pretty)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(tag: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("basalt_ui_test_{tag}_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn backup_restore_and_model_install_roundtrip() {
        let root = temp_root("roundtrip");
        let initial = json!({
            "version": 2,
            "models": [
                { "model": "models/a.basalt", "alias": "ModelA", "max-context": 262144 }
            ],
            "server": { "host": "127.0.0.1", "port": 8080 }
        });
        fs::write(root.join("basalt_config.json"), serde_json::to_string_pretty(&initial).unwrap()).unwrap();

        let bak = create_backup(&root, "baseline", false).expect("backup");
        assert!(bak.exists());

        install_model_into_config(&root, "big.basalt", "Big125B", 262144, 2, "int8", "direct", Some(28))
            .expect("install model");
        let after: Value = serde_json::from_str(&load_basalt_config_raw(&root).unwrap()).unwrap();
        assert_eq!(after["models"].as_array().unwrap().len(), 2);
        assert_eq!(after["models"][1]["resident-budget-gib"], 28);

        restore_backup(&root, &bak, false).expect("restore");
        let restored: Value = serde_json::from_str(&load_basalt_config_raw(&root).unwrap()).unwrap();
        assert_eq!(restored["models"].as_array().unwrap().len(), 1);
        assert_eq!(restored["models"][0]["alias"], "ModelA");

        let _ = fs::remove_dir_all(&root);
    }
}
