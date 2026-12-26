use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::{json, Map, Value};
use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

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
            build_models: "all".to_string(),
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

fn write_backup(root: &Path, label: &str, contents: &str) -> Result<PathBuf, String> {
    let dir = root.join("backups");
    fs::create_dir_all(&dir).map_err(|e| format!("Cannot create backups dir: {e}"))?;

    let slug: String = label
        .trim()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    let ts = Local::now().format("%Y%m%d-%H%M%S-%f");
    let filename = if slug.is_empty() {
        format!("basalt-backup-{ts}.json")
    } else {
        format!("basalt-backup-{ts}-{slug}.json")
    };
    let dest = dir.join(filename);
    let mut file = File::create_new(&dest)
        .map_err(|e| format!("Cannot create backup {}: {e}", dest.display()))?;
    file.write_all(contents.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|e| format!("Cannot save backup {}: {e}", dest.display()))?;
    Ok(dest)
}

/// Creates a timestamped backup snapshot of `basalt_config.json` (plus optional companion configs if requested).
pub fn create_backup(root: &Path, label: &str, include_companions: bool) -> Result<PathBuf, String> {
    let raw = load_basalt_config_raw(root)?;
    let basalt_cfg: Value = serde_json::from_str(&raw).map_err(|e| format!("Current basalt_config.json invalid: {e}"))?;
    if !include_companions {
        return write_backup(root, label, &raw);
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
    write_backup(root, label, &(pretty + "\n"))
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BasaltPackMeta {
    pub arch: String,
    pub name: Option<String>,
    pub native_ctx: Option<u64>,
    pub has_vision: bool,
}

// Borrow the JSON values: tokenizer arrays can account for most of a multi-MiB meta section.
#[derive(Deserialize)]
struct PackMetadata<'a> {
    name: Option<String>,
    #[serde(borrow)]
    gguf_kv: HashMap<String, &'a RawValue>,
}

fn parse_pack_meta(buf: &[u8], has_projector: bool) -> Result<BasaltPackMeta, String> {
    let meta: PackMetadata<'_> = serde_json::from_slice(buf)
        .map_err(|e| format!("Invalid Basalt pack metadata: {e}"))?;
    let text = |key: &str| {
        serde_json::from_str::<String>(meta.gguf_kv.get(key)?.get())
            .ok()
            .filter(|s| !s.trim().is_empty())
    };
    let number = |key: &str| meta.gguf_kv.get(key)?.get().parse::<u64>().ok();
    let arch = text("general.architecture").ok_or("Missing gguf_kv general.architecture")?;
    let has_vision = if arch == "mistral5" {
        // Stock Basalt validates these fields at engine load, not during config check.
        let mut missing: Vec<String> = [
            "block_count",
            "embedding_length",
            "attention.head_count",
            "expert_count",
            "expert_latent_length",
            "gdp.head_count",
        ]
        .into_iter()
        .map(|suffix| format!("mistral5.{suffix}"))
        .filter(|key| !matches!(number(key), Some(1..)))
        .collect();
        if text("mistral5.layer_pattern").is_none() {
            missing.push("mistral5.layer_pattern".into());
        }
        if !missing.is_empty() {
            return Err(format!(
                "Incompatible with stock Basalt: missing or zero {}. Use a compatible pack such as jesdga/Mistral-5-Nano-Basalt. Changing KV or context cannot fix missing metadata.",
                missing.join(", ")
            ));
        }
        matches!(number("mistral5.vision.block_count"), Some(1..))
    } else {
        has_projector
    };
    Ok(BasaltPackMeta {
        native_ctx: number(&format!("{arch}.context_length")),
        name: meta.name.or_else(|| text("general.name")),
        arch,
        has_vision,
    })
}

/// Reads the BASALTMF section table and meta JSON, never the model weights.
pub fn inspect_basalt_pack(path: &Path) -> Result<BasaltPackMeta, String> {
    let read_err = |e| format!("Cannot read {}: {e}", path.display());
    let mut f = File::open(path).map_err(read_err)?;
    let mut hdr = [0u8; 64];
    f.read_exact(&mut hdr).map_err(read_err)?;
    if &hdr[..8] != b"BASALTMF" {
        return Err("Not a Basalt model pack (missing BASALTMF header).".into());
    }
    let version = u32::from_le_bytes(hdr[8..12].try_into().unwrap());
    if version != 2 && version != 3 {
        return Err(format!("Unsupported Basalt pack version {version}."));
    }
    if hdr[24] != 0 {
        return Err("This is a continuation of a split pack. Select part 01 instead.".into());
    }
    let n_sections = u32::from_le_bytes(hdr[12..16].try_into().unwrap()) as usize;
    let extra_parts = hdr[25] as usize;
    if n_sections == 0 || n_sections > 511 || 64 + n_sections * 128 + extra_parts * 40 > 65_536 {
        return Err("Invalid Basalt pack section table.".into());
    }
    let file_len = f.metadata().map_err(read_err)?.len();
    if file_len < u64::from_le_bytes(hdr[16..24].try_into().unwrap()) {
        return Err("Truncated Basalt pack. Finish or retry the download.".into());
    }
    let mut has_projector = false;
    let mut meta_loc = None;
    for _ in 0..n_sections {
        let mut entry = [0u8; 128];
        f.read_exact(&mut entry).map_err(read_err)?;
        let end = entry[..64].iter().position(|&b| b == 0).unwrap_or(64);
        match &entry[..end] {
            b"vision/mmproj" => has_projector = true,
            b"meta" => {
                if entry[112] != 0 {
                    return Err("The metadata is in another part of this split pack.".into());
                }
                let offset = u64::from_le_bytes(entry[64..72].try_into().unwrap());
                let size = u64::from_le_bytes(entry[72..80].try_into().unwrap());
                if size == 0 || size > 64 * 1024 * 1024 || size > file_len.saturating_sub(offset) {
                    return Err("Invalid, incomplete or oversized Basalt metadata section.".into());
                }
                meta_loc = Some((offset, size));
            }
            _ => {}
        }
    }
    let (offset, size) = meta_loc.ok_or("Missing Basalt metadata section.")?;
    f.seek(SeekFrom::Start(offset)).map_err(read_err)?;
    let mut buf = vec![0u8; size as usize];
    f.read_exact(&mut buf).map_err(read_err)?;
    parse_pack_meta(&buf, has_projector)
}

/// Returns valid `--kv` values for a Basalt model architecture (mirrors `data/flags.toml`).
pub fn arch_valid_kv_choices(arch: Option<&str>) -> &'static [&'static str] {
    match arch {
        Some("qwen4exp") => &["int8", "nvfp4", "fp16", "k8v4", "k8v5"],
        Some("qwen35") | Some("qwen35moe") => &["int8", "fp16", "nvfp4", "k8v5"],
        Some("inkling2") => &["fp8", "int8", "nvfp4", "fp16"],
        Some("museglimmer") => &["fp8", "int8", "nvfp4", "fp16"],
        Some("mistral5") => &["fp8", "int8"],
        Some("deepseek41") | Some("ernie55") | Some("gemma4") => &["fp8", "fp16"],
        Some("hy4flash") => &["fp8", "fp16", "f32"],
        Some("glm5next") => &[],
        _ => &["fp8", "int8", "fp16", "nvfp4", "k8v4", "k8v5"],
    }
}

pub fn arch_default_kv(arch: Option<&str>) -> &'static str {
    match arch {
        Some("qwen4exp") | Some("qwen35") | Some("qwen35moe") => "int8",
        Some("inkling2") | Some("mistral5") | Some("deepseek41") | Some("ernie55")
        | Some("gemma4") | Some("hy4flash") | Some("museglimmer") => "fp8",
        Some("glm5next") => "",
        _ => "int8",
    }
}

pub fn arch_supports_ple_io(arch: Option<&str>) -> bool {
    matches!(arch, Some("qwen4exp") | Some("deepseek41") | Some("hy4flash") | None)
}

pub fn arch_supports_expert_profile_save(arch: Option<&str>) -> bool {
    matches!(arch, Some("qwen4exp") | None)
}

pub fn arch_supports_prefill_cpu_share(arch: Option<&str>) -> bool {
    matches!(arch, Some("qwen4exp") | None)
}

pub fn arch_supports_max_running(arch: Option<&str>) -> bool {
    !matches!(arch, Some("ernie55") | Some("glm5next"))
}

/// Reads `BASALT_MODELS:STRING=...` from `<root>/build/CMakeCache.txt`.
/// Returns `None` when not constrained (either no CMakeCache or set to `all`), or `Some(arches)`
/// when the build was narrowed to a subset of architectures.
pub fn read_compiled_basalt_models(root: &Path) -> Option<Vec<String>> {
    let raw = fs::read_to_string(root.join("build").join("CMakeCache.txt")).ok()?;
    for line in raw.lines() {
        if let Some(val) = line.strip_prefix("BASALT_MODELS:STRING=") {
            let trimmed = val.trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("all") {
                return None;
            }
            let list: Vec<String> = trimmed
                .split(';')
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect();
            return if list.is_empty() { None } else { Some(list) };
        }
    }
    None
}

/// Reads `set(BASALT_BUILTIN_MODELS ...)` from `<root>/cmake/models.cmake`.
pub fn read_source_builtin_models(root: &Path) -> Vec<String> {
    let Ok(raw) = fs::read_to_string(root.join("cmake").join("models.cmake")) else {
        return Vec::new();
    };
    for line in raw.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("set(BASALT_BUILTIN_MODELS ") {
            if let Some(inside) = rest.strip_suffix(')') {
                return inside
                    .split_whitespace()
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
        }
    }
    Vec::new()
}

/// Returns a short architecture-compatibility status when a local `.basalt` file cannot run
/// under the currently built `bin/basalt` binary.
pub fn arch_build_warning(
    arch: &str,
    compiled_subset: Option<&[String]>,
    source_builtins: &[String],
) -> Option<(&'static str, String)> {
    let arch_lo = arch.to_ascii_lowercase();
    if !source_builtins.is_empty() && !source_builtins.iter().any(|m| m == &arch_lo) {
        return Some((
            "PULL+BUILD",
            format!(
                "Architecture '{arch}' is not in your current Basalt source checkout (cmake/models.cmake). Run Pull & Build with -DBASALT_MODELS=all in the Build & Git tab."
            ),
        ));
    }
    if let Some(subset) = compiled_subset {
        if !subset.iter().any(|m| m == &arch_lo) {
            return Some((
                "NOT IN BUILD",
                format!(
                    "Current bin/basalt was compiled with -DBASALT_MODELS={} (missing '{arch}'). Rebuild with -DBASALT_MODELS=all in the Build & Git tab.",
                    subset.join(";")
                ),
            ));
        }
    }
    None
}

fn local_pack_path(root: &Path, filename: &str) -> Result<PathBuf, String> {
    let leaf = Path::new(filename);
    if root.as_os_str().is_empty()
        || filename.contains(['/', '\\', ':'])
        || leaf.file_name().and_then(|n| n.to_str()) != Some(filename)
        || leaf.extension().and_then(|s| s.to_str()) != Some("basalt")
    {
        return Err("Select a .basalt file directly inside the local models folder.".into());
    }
    Ok(root.join("models").join(leaf))
}

/// A basename or alias alone is not an identity: another folder may contain the same pack name.
pub fn model_entry_matches(root: &Path, entry: &Value, filename: &str) -> bool {
    let Some(raw) = entry.get("model").and_then(Value::as_str) else {
        return false;
    };
    let path = PathBuf::from(raw.replace('\\', "/"));
    if !path.file_name().is_some_and(|n| n.eq_ignore_ascii_case(filename)) {
        return false;
    }
    let configured = match path.strip_prefix("~") {
        Ok(rest) => match std::env::home_dir() {
            Some(home) => home.join(rest),
            None => return false,
        },
        Err(_) => root.join(path),
    };
    let local = root.join("models").join(filename);
    configured == local
        || matches!((configured.canonicalize(), local.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

// Stage next to the destination so the replace is a single rename, including on Windows.
fn replace_model_config(root: &Path, expected: &str, next: &str) -> Result<(), String> {
    let path = root.join("basalt_config.json");
    let metadata = fs::symlink_metadata(&path).map_err(|e| format!("Cannot inspect config: {e}"))?;
    if !metadata.is_file() || metadata.permissions().readonly() {
        return Err("basalt_config.json must be a writable, regular file.".into());
    }
    let tmp = root.join(format!(".basalt_config-{}-{}.tmp", std::process::id(), Local::now().format("%f")));
    let mut file = File::create_new(&tmp).map_err(|e| format!("Cannot stage config: {e}"))?;
    let written = file.set_permissions(metadata.permissions())
        .and_then(|()| file.write_all(next.as_bytes()))
        .and_then(|()| file.sync_all());
    drop(file);
    let result = written.map_err(|e| format!("Cannot stage config: {e}")).and_then(|()| {
        if load_basalt_config_raw(root)? != expected {
            return Err("basalt_config.json changed on disk. Reload it and try again.".into());
        }
        fs::rename(&tmp, &path).map_err(|e| format!("Cannot replace basalt_config.json: {e}"))
    });
    if let Err(error) = result {
        fs::remove_file(&tmp).map_err(|e| format!("{error} Could not clean up {}: {e}", tmp.display()))?;
        return Err(error);
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub struct UninstallPlan {
    pub path: PathBuf,
    pub size_bytes: u64,
    pub aliases: Vec<String>,
    modified: SystemTime,
    original: Option<String>,
    updated: Option<String>,
}

impl UninstallPlan {
    pub fn prepare(root: &Path, filename: &str) -> Result<Self, String> {
        let path = local_pack_path(root, filename)?;
        let file = fs::symlink_metadata(&path)
            .map_err(|e| format!("Cannot inspect {}: {e}", path.display()))?;
        let models_dir = root.join("models");
        let resolved = models_dir.canonicalize().map_err(|e| format!("Cannot resolve models folder: {e}"))?;
        let root_dir = root.canonicalize().map_err(|e| format!("Cannot resolve Basalt folder: {e}"))?;
        if !file.is_file() || resolved != root_dir.join("models") {
            return Err("Uninstall requires a regular file in the local, unlinked models folder.".into());
        }

        // An incompatible or damaged single-file pack must still be removable.
        let mut header = Vec::new();
        File::open(&path)
            .and_then(|f| f.take(26).read_to_end(&mut header))
            .map_err(|e| format!("Cannot check pack parts: {e}"))?;
        if header.starts_with(b"BASALTMF") && header.len() == 26 && (header[24] != 0 || header[25] != 0) {
            return Err("Cannot uninstall a single part of a split pack. No files were changed.".into());
        }

        let mut plan = Self {
            path,
            size_bytes: file.len(),
            aliases: Vec::new(),
            modified: file.modified().map_err(|e| format!("Cannot check model timestamp: {e}"))?,
            original: None,
            updated: None,
        };
        if !root.join("basalt_config.json").try_exists().map_err(|e| format!("Cannot check config: {e}"))? {
            return Ok(plan);
        }
        let raw = load_basalt_config_raw(root)?;
        let mut cfg: Value = serde_json::from_str(&raw).map_err(|e| format!("Invalid basalt_config.json: {e}"))?;
        let models = cfg.get_mut("models").and_then(Value::as_array_mut)
            .ok_or("basalt_config.json is missing the models array.")?;
        if models.iter().any(|m| m.get("model").and_then(Value::as_str).is_none_or(|s| s.trim().is_empty())) {
            return Err("Invalid model path in basalt_config.json. Fix it before uninstalling.".into());
        }
        models.retain(|entry| {
            if !model_entry_matches(root, entry, filename) {
                return true;
            }
            let alias = entry.get("alias").and_then(Value::as_str).unwrap_or(filename);
            plan.aliases.push(alias.to_owned());
            false
        });
        if !plan.aliases.is_empty() {
            if models.is_empty() {
                return Err("Basalt requires at least one configured model. Install another pack first.".into());
            }
            plan.updated = Some(serde_json::to_string_pretty(&cfg).map_err(|e| e.to_string())? + "\n");
        }
        plan.original = Some(raw);
        Ok(plan)
    }

    pub fn execute(&self, root: &Path) -> Result<(), String> {
        let filename = self.path.file_name().and_then(|n| n.to_str()).ok_or("Invalid model filename.")?;
        if Self::prepare(root, filename)? != *self {
            return Err("The pack or configuration changed. Review the model and confirm again.".into());
        }
        if let (Some(original), Some(updated)) = (&self.original, &self.updated) {
            let backup = write_backup(root, "auto-before-uninstall", original)?;
            replace_model_config(root, original, updated)?;
            if let Err(e) = fs::remove_file(&self.path) {
                replace_model_config(root, updated, original).map_err(|rollback| {
                    format!("Cannot delete {filename}: {e}. Config rollback failed: {rollback} Backup: {}", backup.display())
                })?;
                return Err(format!("Cannot delete {filename}: {e}. The original config was restored."));
            }
        } else {
            fs::remove_file(&self.path).map_err(|e| format!("Cannot delete {filename}: {e}"))?;
        }
        Ok(())
    }

    pub fn config_after_removal(&self) -> Option<&str> {
        self.updated.as_deref().or(self.original.as_deref())
    }
}

/// Keys the Install/Edit form sets with its own controls; "More options" leaves them alone.
pub const INSTALL_DEDICATED_KEYS: &[&str] =
    &["model", "alias", "max-context", "max-running", "kv", "ple-io", "resident-budget-gib"];

/// Adds a downloaded `.basalt` file into `basalt_config.json`, inspecting the pack's
/// `BASALTMF` header so only architecture-valid flags are emitted. `extra_set` and
/// `extra_remove` carry the user's "More options" edits and win over the defaults added here.
#[allow(clippy::too_many_arguments)]
pub fn install_model_into_config(
    root: &Path,
    filename: &str,
    alias: &str,
    max_context: u64,
    max_running: u64,
    kv: &str,
    ple_io: &str,
    resident_budget_gib: Option<u64>,
    extra_set: &Map<String, Value>,
    extra_remove: &BTreeSet<String>,
) -> Result<String, String> {
    let raw = load_basalt_config_raw(root)?;
    let mut cfg: Value = serde_json::from_str(&raw).map_err(|e| format!("Invalid basalt_config.json: {e}"))?;

    let models = cfg
        .get_mut("models")
        .and_then(|m| m.as_array_mut())
        .ok_or_else(|| "basalt_config.json missing 'models' array".to_string())?;

    let pack_path = local_pack_path(root, filename)?;
    let pack_meta = inspect_basalt_pack(&pack_path)?;
    let arch = Some(pack_meta.arch.as_str());
    let alias = alias.trim();
    if alias.is_empty() {
        return Err("Enter a model alias.".into());
    }
    let existing = models.iter().position(|m| model_entry_matches(root, m, filename));
    if models.iter().enumerate().any(|(i, m)| {
        Some(i) != existing && m.get("alias").and_then(Value::as_str) == Some(alias)
    }) {
        return Err(format!("Alias '{alias}' is already in use. Choose a different alias."));
    }

    let rel_model = format!("models/{filename}");
    let safe_slug: String = alias
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect();

    let mut entry = existing.and_then(|i| models[i].as_object()).cloned().unwrap_or_default();
    entry.entry("model").or_insert(json!(rel_model));
    entry.insert("alias".into(), json!(alias));
    entry.entry("gpu").or_insert(json!("0"));
    entry.insert("max-context".into(), json!(max_context));
    if arch_supports_max_running(arch) && max_running > 0 {
        entry.insert("max-running".into(), json!(max_running));
    } else {
        entry.remove("max-running");
    }

    let valid_kvs = arch_valid_kv_choices(arch);
    if !valid_kvs.is_empty() {
        let effective_kv = if valid_kvs.contains(&kv) { kv } else { arch_default_kv(arch) };
        entry.insert("kv".into(), json!(effective_kv));
    } else {
        entry.remove("kv");
    }

    if arch_supports_ple_io(arch) && !ple_io.trim().is_empty() {
        entry.insert("ple-io".into(), json!(ple_io));
    } else {
        entry.remove("ple-io");
    }

    if let Some(gb) = resident_budget_gib.filter(|&n| n > 0) {
        entry.insert("resident-budget-gib".into(), json!(gb));
        if arch_supports_prefill_cpu_share(arch) {
            entry.entry("prefill-cpu-share").or_insert(json!(0.55));
        }
        let reserve = if arch == Some("mistral5") { 512 } else { 1024 };
        entry.entry("vram-reserve-mib").or_insert(json!(reserve));
        if arch == Some("qwen4exp") {
            entry.entry("conversation-cache-disk-mib").or_insert(json!(0));
        }
    } else {
        entry.remove("resident-budget-gib");
    }
    if !arch_supports_prefill_cpu_share(arch) {
        entry.remove("prefill-cpu-share");
    }

    if pack_meta.has_vision && existing.is_none() {
        entry.insert("vision".into(), json!("dynamic"));
    } else if !pack_meta.has_vision {
        entry.remove("vision");
    }
    entry.entry("fit-max-tokens").or_insert(json!(true));
    if !matches!(arch, Some("gemma4") | Some("glm5next")) {
        entry.entry("reasoning-effort").or_insert(json!("high"));
    }
    if arch_supports_expert_profile_save(arch) {
        entry.entry("expert-profile-save").or_insert(json!(format!("profiles/{safe_slug}.prof")));
    } else {
        entry.remove("expert-profile-save");
    }
    entry.entry("conversation-cache-dir").or_insert(json!(format!("cache/conversations-{safe_slug}")));

    for k in extra_remove {
        if !INSTALL_DEDICATED_KEYS.contains(&k.as_str()) {
            entry.remove(k);
        }
    }
    for (k, v) in extra_set {
        if !INSTALL_DEDICATED_KEYS.contains(&k.as_str()) {
            entry.insert(k.clone(), v.clone());
        }
    }

    if let Some(i) = existing {
        models[i] = Value::Object(entry);
    } else {
        models.push(Value::Object(entry));
    }

    let pretty = serde_json::to_string_pretty(&cfg).map_err(|e| e.to_string())? + "\n";
    write_backup(root, "auto-before-install", &raw)?;
    replace_model_config(root, &raw, &pretty)?;
    Ok(pretty)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::UNIX_EPOCH;

    fn temp_root(tag: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("basalt_ui_test_{tag}_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_synthetic_basalt_pack(path: &Path, meta_json: &str, include_vision: bool) {
        let mut sections: Vec<(&str, Vec<u8>)> = vec![("meta", meta_json.as_bytes().to_vec())];
        if include_vision {
            sections.push(("vision/mmproj", vec![1, 2, 3, 4]));
        }
        let header_size = 64usize;
        let table_size = sections.len() * 128;
        let mut offset = (header_size + table_size) as u64;

        let mut hdr = [0u8; 64];
        hdr[0..8].copy_from_slice(b"BASALTMF");
        hdr[8..12].copy_from_slice(&2u32.to_le_bytes());
        hdr[12..16].copy_from_slice(&(sections.len() as u32).to_le_bytes());

        let mut f = File::create(path).unwrap();
        f.write_all(&hdr).unwrap();
        for (name, data) in &sections {
            let mut entry = [0u8; 128];
            entry[..name.len()].copy_from_slice(name.as_bytes());
            entry[64..72].copy_from_slice(&offset.to_le_bytes());
            entry[72..80].copy_from_slice(&(data.len() as u64).to_le_bytes());
            f.write_all(&entry).unwrap();
            offset += data.len() as u64;
        }
        for (_, data) in &sections {
            f.write_all(data).unwrap();
        }
    }

    #[test]
    fn backup_restore_and_model_install_roundtrip() {
        let root = temp_root("roundtrip");
        fs::create_dir(root.join("models")).unwrap();
        write_synthetic_basalt_pack(
            &root.join("models").join("big.basalt"),
            r#"{"gguf_kv":{"general.architecture":"qwen4exp"}}"#,
            false,
        );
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

        assert!(install_model_into_config(&root, "big.basalt", "ModelA", 262144, 2, "int8", "direct", None, &Map::new(), &BTreeSet::new()).is_err());
        install_model_into_config(&root, "big.basalt", "Big125B", 262144, 2, "int8", "direct", Some(28), &Map::new(), &BTreeSet::new())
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

    #[test]
    fn inspect_basalt_pack_and_arch_aware_install_emit_only_valid_flags() {
        let root = temp_root("arch_aware");
        fs::create_dir_all(root.join("models")).unwrap();
        fs::create_dir_all(root.join("build")).unwrap();
        fs::create_dir_all(root.join("cmake")).unwrap();

        fs::write(
            root.join("basalt_config.json"),
            r#"{"version": 2, "models": [], "server": {"host": "127.0.0.1", "port": 8080}}"#,
        )
        .unwrap();
        fs::write(
            root.join("build").join("CMakeCache.txt"),
            "BASALT_MODELS:STRING=qwen4exp;qwen35moe\n",
        )
        .unwrap();
        fs::write(
            root.join("cmake").join("models.cmake"),
            "set(BASALT_BUILTIN_MODELS qwen4exp qwen35 inkling2)\n",
        )
        .unwrap();

        // 1. Mistral 5 pack WITHOUT vision/mmproj
        let mut m5_meta = json!({
            "arch": "mistral5", "name": "Mistral 5 Nano", "gguf_kv": {
                "general.architecture": "mistral5", "mistral5.context_length": 1048576,
                "mistral5.block_count": 44, "mistral5.embedding_length": 3072,
                "mistral5.attention.head_count": 16, "mistral5.expert_count": 512,
                "mistral5.expert_latent_length": 768, "mistral5.gdp.head_count": 24,
                "mistral5.layer_pattern": "M-M"
            }
        });
        let m5_path = root.join("models").join("Mistral-5-Nano.basalt");
        write_synthetic_basalt_pack(&m5_path, &m5_meta.to_string(), false);
        let meta = inspect_basalt_pack(&m5_path).expect("inspect mistral5");
        assert_eq!(meta.arch, "mistral5");
        assert_eq!(meta.native_ctx, Some(1_048_576));
        assert!(!meta.has_vision);

        // Passing invalid kv="nvfp4" + ple_io="direct" must normalize to fp8 and omit ple-io/vision/expert-profile-save/prefill-cpu-share
        install_model_into_config(&root, "Mistral-5-Nano.basalt", "Mistral-5-Nano", 262_144, 2, "nvfp4", "direct", Some(38), &Map::new(), &BTreeSet::new())
            .expect("install mistral5");

        // 2. Inkling 2 Mini WITH vision/mmproj
        let ink_meta = r#"{"format":"basalt","version":2,"name":"Inkling 2 Mini","arch":"inkling2","gguf_kv":{"general.architecture":"inkling2","inkling2.context_length":1048576}}"#;
        let ink_path = root.join("models").join("Inkling-2-Mini.basalt");
        write_synthetic_basalt_pack(&ink_path, ink_meta, true);
        install_model_into_config(&root, "Inkling-2-Mini.basalt", "Inkling-2-Mini", 262_144, 4, "fp8", "direct", None, &Map::new(), &BTreeSet::new())
            .expect("install inkling2");

        let cfg: Value = serde_json::from_str(&load_basalt_config_raw(&root).unwrap()).unwrap();
        let m5 = &cfg["models"][0];
        assert_eq!(m5["kv"], "fp8");
        assert!(m5.get("ple-io").is_none());
        assert!(m5.get("vision").is_none());
        assert!(m5.get("expert-profile-save").is_none());
        assert!(m5.get("prefill-cpu-share").is_none());
        assert_eq!(m5["vram-reserve-mib"], 512);

        let ink = &cfg["models"][1];
        assert_eq!(ink["kv"], "fp8");
        assert_eq!(ink["vision"], "dynamic");
        assert!(ink.get("ple-io").is_none());
        assert!(ink.get("expert-profile-save").is_none());

        // "More options" edits win over added defaults but never touch the dedicated keys.
        let extra = json!({"spec": 4, "kv": "fp16", "late-edit-checkpoint": true}).as_object().unwrap().clone();
        let removed: BTreeSet<String> = ["reasoning-effort", "alias", "vision"].iter().map(|s| s.to_string()).collect();
        install_model_into_config(&root, "Inkling-2-Mini.basalt", "Inkling-2-Mini", 262_144, 4, "fp8", "direct", None, &extra, &removed)
            .expect("edit inkling2 with extra options");
        let cfg: Value = serde_json::from_str(&load_basalt_config_raw(&root).unwrap()).unwrap();
        let ink = &cfg["models"][1];
        assert_eq!(ink["spec"], 4);
        assert_eq!(ink["late-edit-checkpoint"], true);
        assert_eq!(ink["kv"], "fp8");
        assert_eq!(ink["alias"], "Inkling-2-Mini");
        assert!(ink.get("reasoning-effort").is_none());
        assert!(ink.get("vision").is_none());
        assert_eq!(cfg["models"][0]["alias"], "Mistral-5-Nano");
        m5_meta["gguf_kv"]["mistral5.vision.block_count"] = json!(30);
        write_synthetic_basalt_pack(&m5_path, &m5_meta.to_string(), false);
        assert!(inspect_basalt_pack(&m5_path).unwrap().has_vision);

        // Check CMakeCache & models.cmake build warning detection
        let compiled = read_compiled_basalt_models(&root);
        let builtins = read_source_builtin_models(&root);
        assert_eq!(arch_build_warning("qwen4exp", compiled.as_deref(), &builtins), None);
        assert_eq!(arch_build_warning("inkling2", compiled.as_deref(), &builtins).unwrap().0, "NOT IN BUILD");
        assert_eq!(arch_build_warning("mistral5", compiled.as_deref(), &builtins).unwrap().0, "PULL+BUILD");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn incompatible_mistral_pack_is_flagged_before_install() {
        let root = temp_root("bad_mistral");
        let dir = root.join("models");
        fs::create_dir(&dir).unwrap();
        let config = r#"{"version":2,"models":[{"model":"models/working.basalt"}]}"#;
        fs::write(root.join("basalt_config.json"), config).unwrap();
        let bad = json!({"arch":"mistral5","gguf_kv":{
            "general.architecture":"mistral5", "mistral5.block_count":44,
            "mistral5.embedding_length":3072, "mistral5.expert_count":512,
            "mistral5.gdp.head_count":0, "mistral5.layer_pattern":"M-M"
        }});
        write_synthetic_basalt_pack(&dir.join("nano.basalt"), &bad.to_string(), false);
        let packs = crate::hf::list_local_basalt_files(&dir, &[]).unwrap();
        let error = packs[0].meta.as_ref().unwrap_err();
        assert!(error.contains("mistral5.attention.head_count"));
        assert!(error.contains("mistral5.expert_latent_length"));
        assert!(error.contains("mistral5.gdp.head_count"));
        let result = install_model_into_config(&root, "nano.basalt", "Nano", 262144, 2, "fp8", "", None, &Map::new(), &BTreeSet::new());
        assert_eq!(&result.unwrap_err(), error);
        assert_eq!(load_basalt_config_raw(&root).unwrap(), config);
        assert!(list_backups(&root).is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn uninstall_previews_exact_paths_and_preserves_other_models_and_settings() {
        let root = temp_root("uninstall");
        let dir = root.join("models");
        fs::create_dir(&dir).unwrap();
        let pack = dir.join("bad.basalt");
        fs::write(&pack, b"incompatible").unwrap();
        fs::write(dir.join("keep.basalt"), b"keep").unwrap();
        fs::create_dir(root.join("elsewhere")).unwrap();
        let other = root.join("elsewhere").join("bad.basalt");
        fs::write(&other, b"other").unwrap();
        let mut cfg = json!({"version":2, "engine":{"custom":true}, "server":{"port":8080}, "models":[
            {"alias":"main","model":"models/keep.basalt","kv":"int8"},
            {"alias":"other","model":other},
            {"alias":"local","model":"models/bad.basalt"},
            {"alias":"relative","model":r".\models\bad.basalt"},
            {"alias":"absolute","model":pack}
        ]});
        let raw = cfg.to_string();
        fs::write(root.join("basalt_config.json"), &raw).unwrap();
        let plan = UninstallPlan::prepare(&root, "bad.basalt").unwrap();
        assert_eq!(plan.aliases, ["local", "relative", "absolute"]);
        assert!(pack.exists());
        assert_eq!(load_basalt_config_raw(&root).unwrap(), raw);
        assert!(list_backups(&root).is_empty());

        plan.execute(&root).unwrap();
        assert!(!pack.exists());
        assert_eq!(fs::read(other).unwrap(), b"other");
        assert_eq!(fs::read(dir.join("keep.basalt")).unwrap(), b"keep");
        cfg["models"].as_array_mut().unwrap().truncate(2);
        let written = load_basalt_config_raw(&root).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&written).unwrap(), cfg);
        assert_eq!(plan.config_after_removal(), Some(written.as_str()));
        let backups = list_backups(&root);
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read_to_string(&backups[0].path).unwrap(), raw);

        fs::write(&pack, b"download only").unwrap();
        let download = UninstallPlan::prepare(&root, "bad.basalt").unwrap();
        assert!(download.aliases.is_empty());
        download.execute(&root).unwrap();
        assert!(!pack.exists());
        assert_eq!(load_basalt_config_raw(&root).unwrap(), written);
        assert_eq!(list_backups(&root).len(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn uninstall_rejects_unsafe_or_changed_targets_and_requires_a_backup() {
        let root = temp_root("uninstall_guard");
        let dir = root.join("models");
        fs::create_dir(&dir).unwrap();
        let pack = dir.join("a.basalt");
        fs::write(&pack, b"single").unwrap();
        let config = root.join("basalt_config.json");
        fs::write(&config, r#"{"version":2,"models":[{"model":"models/a.basalt"},{"model":"./models/a.basalt","alias":"second"}]}"#).unwrap();
        assert!(UninstallPlan::prepare(&root, "a.basalt").unwrap_err().contains("another pack"));
        for unsafe_name in ["../a.basalt", r"..\a.basalt", "a.basalt.part", "basalt_config.json"] {
            assert!(UninstallPlan::prepare(&root, unsafe_name).is_err());
        }
        let raw = r#"{"version":2,"models":[{"model":"models/a.basalt"},{"model":"models/b.basalt"}]}"#;
        fs::write(&config, raw).unwrap();
        let stale = UninstallPlan::prepare(&root, "a.basalt").unwrap();
        fs::write(&config, raw.replace("b.basalt", "c.basalt")).unwrap();
        assert!(stale.execute(&root).unwrap_err().contains("changed"));
        fs::write(&config, "not JSON").unwrap();
        assert!(stale.execute(&root).is_err());
        assert_eq!(load_basalt_config_raw(&root).unwrap(), "not JSON");
        fs::write(&config, raw).unwrap();
        fs::write(&pack, b"replacement").unwrap();
        assert!(stale.execute(&root).is_err());
        let fresh = UninstallPlan::prepare(&root, "a.basalt").unwrap();
        fs::write(root.join("backups"), "not a directory").unwrap();
        assert!(fresh.execute(&root).is_err());
        assert_eq!(fs::read(&pack).unwrap(), b"replacement");
        assert_eq!(load_basalt_config_raw(&root).unwrap(), raw);
        let mut header = [0u8; 64];
        header[..8].copy_from_slice(b"BASALTMF");
        header[8..12].copy_from_slice(&3u32.to_le_bytes());
        header[25] = 1;
        fs::write(&pack, header).unwrap();
        assert!(UninstallPlan::prepare(&root, "a.basalt").unwrap_err().contains("split pack"));
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn locked_pack_restores_original_configuration() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = temp_root("uninstall_locked");
        let dir = root.join("models");
        fs::create_dir(&dir).unwrap();
        let pack = dir.join("locked.basalt");
        fs::write(&pack, b"locked").unwrap();
        let raw = r#"{"version":2,"models":[{"model":"models/locked.basalt"},{"model":"models/other.basalt"}]}"#;
        fs::write(root.join("basalt_config.json"), raw).unwrap();
        let plan = UninstallPlan::prepare(&root, "locked.basalt").unwrap();
        let lock = File::options().read(true).share_mode(1).open(&pack).unwrap();
        let error = plan.execute(&root).unwrap_err();
        assert!(error.contains("restored"), "{error}");
        drop(lock);
        assert_eq!(fs::read(&pack).unwrap(), b"locked");
        assert_eq!(load_basalt_config_raw(&root).unwrap(), raw);
        fs::remove_dir_all(root).unwrap();
    }
}
