use super::patch::{inspect_codex_toml, inspect_hermes_yaml, parse_jsonc};
use super::unsloth::{
    detect_running_unsloth_url, inspect_unsloth_db, resolve_unsloth_studio_root,
};
use super::{
    normalize_base_url, openai_v1_url, BasaltModelInfo, DetectedEditor, EditorKind,
    EditorSyncStatus, VscodiumExtensions,
};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

// ============================================================================
// Environment & Path Discovery Helpers
// ============================================================================

fn user_home() -> PathBuf {
    std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."))
}

fn appdata_roaming() -> PathBuf {
    std::env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| user_home().join("AppData").join("Roaming"))
}

fn appdata_local() -> PathBuf {
    std::env::var("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| user_home().join("AppData").join("Local"))
}

fn find_in_path(names: &[&str]) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for name in names {
            let cand = dir.join(name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

fn find_vsix_in_basalt(basalt_root: &Path) -> Option<PathBuf> {
    let dir = basalt_root.join("vscode-basalt-provider");
    let entries = fs::read_dir(&dir).ok()?;
    let mut vsixes: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("vsix"))
        .collect();
    vsixes.sort();
    vsixes.pop()
}

fn find_basalt_vscode_ext(ext_root: &Path) -> Option<String> {
    find_extension_by_prefixes(ext_root, &["local.basalt-copilot-provider-"])
}

fn find_extension_by_prefixes(ext_root: &Path, prefixes: &[&str]) -> Option<String> {
    let entries = fs::read_dir(ext_root).ok()?;
    for e in entries.flatten() {
        if !e.path().is_dir() {
            continue;
        }
        let name = e.file_name().to_string_lossy().to_string();
        let lower = name.to_ascii_lowercase();
        if prefixes.iter().any(|p| lower.starts_with(&p.to_ascii_lowercase())) {
            return Some(name);
        }
    }
    None
}

pub(super) fn opencode_config_path(home: &Path) -> PathBuf {
    let dir = home.join(".config").join("opencode");
    let jsonc = dir.join("opencode.jsonc");
    let json = dir.join("opencode.json");
    if jsonc.exists() || !json.exists() {
        jsonc
    } else {
        json
    }
}

pub(super) fn find_opencode_cli(local: &Path) -> Option<PathBuf> {
    let desktop_cli = local
        .join("Programs")
        .join("ai.opencode.desktop")
        .join("resources")
        .join("opencode-cli.exe");
    if desktop_cli.is_file() {
        Some(desktop_cli)
    } else {
        find_in_path(&["opencode-cli.exe", "opencode.exe", "opencode.cmd", "opencode"])
    }
}

fn compute_model_diff(
    expected: &[BasaltModelInfo],
    listed: &[String],
) -> (Vec<String>, Vec<String>) {
    let listed_set: HashSet<&str> = listed.iter().map(|s| s.as_str()).collect();
    let expected_set: HashSet<&str> = expected.iter().map(|m| m.id.as_str()).collect();
    let missing = expected
        .iter()
        .filter(|m| !listed_set.contains(m.id.as_str()))
        .map(|m| m.id.clone())
        .collect();
    let stale = listed
        .iter()
        .filter(|id| !expected_set.contains(id.as_str()))
        .cloned()
        .collect();
    (missing, stale)
}

pub(super) fn urls_match(actual: Option<&str>, expected: &str) -> bool {
    let Some(a) = actual else {
        return false;
    };
    a.trim().trim_end_matches('/').eq_ignore_ascii_case(expected.trim().trim_end_matches('/'))
}

// ============================================================================
// Editor Detection & Inspection
// ============================================================================

pub fn detect_editors(
    basalt_root: &Path,
    base_url: &str,
    models: &[BasaltModelInfo],
) -> Vec<DetectedEditor> {
    let home = user_home();
    let roaming = appdata_roaming();
    let local = appdata_local();
    let norm_base = normalize_base_url(base_url);
    let v1_url = openai_v1_url(&norm_base);
    let vsix = find_vsix_in_basalt(basalt_root);

    let mut out = Vec::new();
    for &kind in EditorKind::ALL {
        let ed = match kind {
            EditorKind::OpenCode => detect_opencode(&home, &local, &v1_url, models),
            EditorKind::Zed => detect_zed(&roaming, &local, &norm_base, models),
            EditorKind::VsCode => detect_vscode_family(
                EditorKind::VsCode,
                roaming.join("Code").join("User").join("settings.json"),
                home.join(".vscode").join("extensions"),
                &[
                    PathBuf::from(r"C:\Program Files\Microsoft VS Code\bin\code.cmd"),
                    local.join("Programs").join("Microsoft VS Code").join("bin").join("code.cmd"),
                ],
                &["code.cmd", "code.exe", "code"],
                &norm_base,
                models,
                vsix.as_ref(),
            ),
            EditorKind::VsCodium => detect_vscodium(&home, &roaming, &local, &v1_url, models),
            EditorKind::UnslothStudio => {
                detect_unsloth_studio(&home, &roaming, &local, &v1_url, models)
            }
            EditorKind::VsCodeInsiders => detect_vscode_family(
                EditorKind::VsCodeInsiders,
                roaming.join("Code - Insiders").join("User").join("settings.json"),
                home.join(".vscode-insiders").join("extensions"),
                &[
                    PathBuf::from(r"C:\Program Files\Microsoft VS Code Insiders\bin\code-insiders.cmd"),
                    local.join("Programs").join("Microsoft VS Code Insiders").join("bin").join("code-insiders.cmd"),
                ],
                &["code-insiders.cmd", "code-insiders.exe", "code-insiders"],
                &norm_base,
                models,
                vsix.as_ref(),
            ),
            EditorKind::HermesAgent => detect_hermes(&home, &local, &v1_url, models),
            EditorKind::ContinueExt => detect_continue(&home, &v1_url, models),
            EditorKind::ClaudeCode => detect_claude_code(&home, &norm_base, models),
            EditorKind::CodexCli => detect_codex(&home, &v1_url, models),
            EditorKind::Cursor => detect_vscode_family(
                EditorKind::Cursor,
                roaming.join("Cursor").join("User").join("settings.json"),
                home.join(".cursor").join("extensions"),
                &[local.join("Programs").join("cursor").join("resources").join("app").join("bin").join("cursor.cmd")],
                &["cursor.cmd", "cursor.exe", "cursor"],
                &norm_base,
                models,
                vsix.as_ref(),
            ),
            EditorKind::Windsurf => detect_vscode_family(
                EditorKind::Windsurf,
                roaming.join("Windsurf").join("User").join("settings.json"),
                home.join(".windsurf").join("extensions"),
                &[local.join("Programs").join("Windsurf").join("bin").join("windsurf.cmd")],
                &["windsurf.cmd", "windsurf.exe", "windsurf"],
                &norm_base,
                models,
                vsix.as_ref(),
            ),
        };
        out.push(ed);
    }
    out
}

fn detect_opencode(
    home: &Path,
    local: &Path,
    v1_url: &str,
    models: &[BasaltModelInfo],
) -> DetectedEditor {
    let config_path = opencode_config_path(home);
    let config_exists = config_path.exists();
    let cli_path = find_opencode_cli(local);
    let app_dir_exists = local.join("Programs").join("ai.opencode.desktop").is_dir();
    let detected = config_exists || cli_path.is_some() || app_dir_exists;

    let mut details = Vec::new();
    if app_dir_exists {
        details.push("Desktop app");
    } else if cli_path.is_some() {
        details.push("CLI");
    }
    if config_exists {
        details.push("opencode.jsonc");
    }

    let mut configured_url = None;
    let mut configured_default = None;
    let mut listed_models = Vec::new();
    let mut status = if detected {
        EditorSyncStatus::NotConfigured
    } else {
        EditorSyncStatus::NotDetected
    };

    if config_exists {
        if let Ok(raw) = fs::read_to_string(&config_path) {
            if let Ok(val) = parse_jsonc(&raw) {
                configured_default = val.get("model").and_then(|v| v.as_str()).map(String::from);
                if let Some(basalt) = val.get("providers").and_then(|p| p.get("basalt")) {
                    configured_url = basalt
                        .get("settings")
                        .and_then(|s| s.get("baseURL"))
                        .and_then(|v| v.as_str())
                        .map(String::from);
                    if let Some(mobj) = basalt.get("models").and_then(|m| m.as_object()) {
                        for k in mobj.keys() {
                            listed_models.push(k.clone());
                        }
                    }
                    let (missing, stale) = compute_model_diff(models, &listed_models);
                    status = if urls_match(configured_url.as_deref(), v1_url)
                        && missing.is_empty()
                        && stale.is_empty()
                    {
                        EditorSyncStatus::Synced
                    } else {
                        EditorSyncStatus::OutOfSync
                    };
                }
            }
        }
    }

    let (missing_models, stale_models) = if status == EditorSyncStatus::NotConfigured || status == EditorSyncStatus::NotDetected {
        (models.iter().map(|m| m.id.clone()).collect(), Vec::new())
    } else {
        compute_model_diff(models, &listed_models)
    };

    DetectedEditor {
        kind: EditorKind::OpenCode,
        detected,
        detection_details: if details.is_empty() { "Not installed".into() } else { details.join(" + ") },
        config_path,
        config_exists,
        status,
        configured_url,
        configured_default_model: configured_default,
        listed_models,
        dynamic_model_discovery: false,
        missing_models,
        stale_models,
        extension_installed: None,
        vsix_available: None,
        cli_path,
        web_url: None,
        vscodium_exts: VscodiumExtensions::default(),
        note: Some("Preserves permissions, policies, MCP servers, Strata provider, and JSONC comments.".into()),
        warning: None,
    }
}

fn detect_zed(
    roaming: &Path,
    local: &Path,
    base_url: &str,
    models: &[BasaltModelInfo],
) -> DetectedEditor {
    let config_path = roaming.join("Zed").join("settings.json");
    let config_exists = config_path.exists();
    let app_exe = local.join("Programs").join("Zed").join("Zed.exe");
    let cli_path = if app_exe.is_file() {
        Some(app_exe)
    } else {
        find_in_path(&["zed.exe", "zed"])
    };
    let detected = config_exists || cli_path.is_some() || local.join("Programs").join("Zed").is_dir();

    let mut details = Vec::new();
    if cli_path.is_some() || local.join("Programs").join("Zed").is_dir() {
        details.push("Zed.exe");
    }
    if config_exists {
        details.push("settings.json");
    }

    let mut configured_url = None;
    let mut configured_default = None;
    let mut listed_models = Vec::new();
    let mut status = if detected {
        EditorSyncStatus::NotConfigured
    } else {
        EditorSyncStatus::NotDetected
    };

    if config_exists {
        if let Ok(raw) = fs::read_to_string(&config_path) {
            if let Ok(val) = parse_jsonc(&raw) {
                if let Some(dm) = val.get("agent").and_then(|a| a.get("default_model")) {
                    let prov = dm.get("provider").and_then(|v| v.as_str()).unwrap_or("");
                    let mdl = dm.get("model").and_then(|v| v.as_str()).unwrap_or("");
                    if !mdl.is_empty() {
                        configured_default = Some(if prov.is_empty() {
                            mdl.to_string()
                        } else {
                            format!("{prov}/{mdl}")
                        });
                    }
                }
                if let Some(lc) = val.get("language_models").and_then(|lm| lm.get("llama.cpp")) {
                    configured_url = lc.get("api_url").and_then(|v| v.as_str()).map(String::from);
                    if let Some(arr) = lc.get("available_models").and_then(|v| v.as_array()) {
                        for item in arr {
                            if let Some(name) = item.get("name").and_then(|v| v.as_str()) {
                                listed_models.push(name.to_string());
                            }
                        }
                    }
                    let (missing, stale) = compute_model_diff(models, &listed_models);
                    status = if urls_match(configured_url.as_deref(), base_url)
                        && missing.is_empty()
                        && stale.is_empty()
                    {
                        EditorSyncStatus::Synced
                    } else {
                        EditorSyncStatus::OutOfSync
                    };
                }
            }
        }
    }

    let (missing_models, stale_models) = if status == EditorSyncStatus::NotConfigured || status == EditorSyncStatus::NotDetected {
        (models.iter().map(|m| m.id.clone()).collect(), Vec::new())
    } else {
        compute_model_diff(models, &listed_models)
    };

    DetectedEditor {
        kind: EditorKind::Zed,
        detected,
        detection_details: if details.is_empty() { "Not installed".into() } else { details.join(" + ") },
        config_path,
        config_exists,
        status,
        configured_url,
        configured_default_model: configured_default,
        listed_models,
        dynamic_model_discovery: false,
        missing_models,
        stale_models,
        extension_installed: None,
        vsix_available: None,
        cli_path,
        web_url: None,
        vscodium_exts: VscodiumExtensions::default(),
        note: Some("Configures language_models[\"llama.cpp\"] while keeping openai_compatible (e.g. Strata) and agent_servers intact.".into()),
        warning: None,
    }
}

#[allow(clippy::too_many_arguments)]
fn detect_vscode_family(
    kind: EditorKind,
    config_path: PathBuf,
    ext_root: PathBuf,
    candidate_clis: &[PathBuf],
    path_names: &[&str],
    base_url: &str,
    models: &[BasaltModelInfo],
    vsix: Option<&PathBuf>,
) -> DetectedEditor {
    let config_exists = config_path.exists();
    let cli_path = candidate_clis
        .iter()
        .find(|p| p.is_file())
        .cloned()
        .or_else(|| find_in_path(path_names));
    let ext_installed = find_basalt_vscode_ext(&ext_root);
    let user_dir_exists = config_path.parent().map(|p| p.is_dir()).unwrap_or(false);
    let detected = config_exists || cli_path.is_some() || ext_installed.is_some() || user_dir_exists;

    let mut details = Vec::new();
    if cli_path.is_some() {
        details.push("CLI found");
    }
    if config_exists {
        details.push("settings.json");
    } else if user_dir_exists {
        details.push("User profile");
    }
    if let Some(ref ext) = ext_installed {
        details.push(ext.as_str());
    }

    let mut configured_url = None;
    if config_exists {
        if let Ok(raw) = fs::read_to_string(&config_path) {
            if let Ok(val) = parse_jsonc(&raw) {
                configured_url = val
                    .get("basalt-copilot.serverUrl")
                    .and_then(|v| v.as_str())
                    .map(String::from);
            }
        }
    }

    let effective_url = configured_url
        .clone()
        .or_else(|| ext_installed.as_ref().map(|_| "http://127.0.0.1:8080".to_string()));

    let status = if !detected {
        EditorSyncStatus::NotDetected
    } else if ext_installed.is_some() {
        if urls_match(effective_url.as_deref(), base_url) {
            EditorSyncStatus::Synced
        } else {
            EditorSyncStatus::OutOfSync
        }
    } else if configured_url.is_some() {
        EditorSyncStatus::OutOfSync
    } else {
        EditorSyncStatus::NotConfigured
    };

    let listed_models: Vec<String> = if ext_installed.is_some() {
        models.iter().map(|m| m.id.clone()).collect()
    } else {
        Vec::new()
    };

    let note = if let Some(ref ext) = ext_installed {
        Some(format!(
            "Extension {ext} auto-discovers all Basalt models dynamically from /v1/models into Chat."
        ))
    } else if vsix.is_some() {
        Some("Basalt Provider .vsix found in Basalt folder — click Install .vsix or Configure Basalt to wire Chat.".into())
    } else {
        Some("Install local.basalt-copilot-provider extension (or Continue / OpenCode Chat) to expose Basalt models inside this editor.".into())
    };

    DetectedEditor {
        kind,
        detected,
        detection_details: if details.is_empty() { "Not installed".into() } else { details.join(" + ") },
        config_path,
        config_exists,
        status,
        configured_url: effective_url,
        configured_default_model: None,
        listed_models,
        dynamic_model_discovery: ext_installed.is_some(),
        missing_models: Vec::new(),
        stale_models: Vec::new(),
        extension_installed: ext_installed,
        vsix_available: vsix.cloned(),
        cli_path,
        web_url: None,
        vscodium_exts: VscodiumExtensions::default(),
        note,
        warning: None,
    }
}

fn detect_vscodium(
    home: &Path,
    roaming: &Path,
    local: &Path,
    v1_url: &str,
    models: &[BasaltModelInfo],
) -> DetectedEditor {
    let config_path = if cfg!(target_os = "macos") {
        home.join("Library")
            .join("Application Support")
            .join("VSCodium")
            .join("User")
            .join("settings.json")
    } else if cfg!(windows) {
        roaming.join("VSCodium").join("User").join("settings.json")
    } else {
        home.join(".config")
            .join("VSCodium")
            .join("User")
            .join("settings.json")
    };
    let ext_root = home.join(".vscode-oss").join("extensions");
    let candidate_clis: Vec<PathBuf> = if cfg!(windows) {
        vec![
            PathBuf::from(r"C:\Program Files\VSCodium\bin\codium.cmd"),
            local.join("Programs").join("VSCodium").join("bin").join("codium.cmd"),
        ]
    } else if cfg!(target_os = "macos") {
        vec![PathBuf::from(
            "/Applications/VSCodium.app/Contents/Resources/app/bin/codium",
        )]
    } else {
        vec![
            PathBuf::from("/usr/bin/codium"),
            PathBuf::from("/usr/share/codium/bin/codium"),
            PathBuf::from("/snap/bin/codium"),
        ]
    };

    let config_exists = config_path.exists();
    let user_dir_exists = config_path.parent().map(|p| p.is_dir()).unwrap_or(false);
    let cli_path = candidate_clis
        .iter()
        .find(|p| p.is_file())
        .cloned()
        .or_else(|| find_in_path(&["codium.cmd", "codium.exe", "codium"]));

    let opencode_chat = find_extension_by_prefixes(
        &ext_root,
        &["kwickramasekara.opencode-chat-unofficial-", "opencode-chat-"],
    );
    let continue_ext = find_extension_by_prefixes(&ext_root, &["continue.continue-"]);
    let mut other_chat_exts = Vec::new();
    for (prefix, label) in [
        ("saoudrizwan.claude-dev-", "Cline"),
        ("rooveterinaryinc.roo-cline-", "Roo Code"),
        ("kilocode.kilo-code-", "Kilo Code"),
    ] {
        if find_extension_by_prefixes(&ext_root, &[prefix]).is_some() {
            other_chat_exts.push(label.to_string());
        }
    }

    let opencode_cli_path = find_opencode_cli(local);
    let opencode_on_path = find_in_path(&["opencode.exe", "opencode.cmd", "opencode"]).is_some();
    let oc_cfg_path = opencode_config_path(home);
    let cont_cfg_path = home.join(".continue").join("config.json");

    let mut opencode_path_configured = None;
    if config_exists {
        if let Ok(raw) = fs::read_to_string(&config_path) {
            if let Ok(val) = parse_jsonc(&raw) {
                opencode_path_configured = val
                    .get("opencode.path")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
            }
        }
    }

    let detected = config_exists
        || cli_path.is_some()
        || user_dir_exists
        || opencode_chat.is_some()
        || continue_ext.is_some()
        || !other_chat_exts.is_empty();

    let mut details = Vec::new();
    if cli_path.is_some() {
        details.push("codium CLI".to_string());
    }
    if config_exists {
        details.push("settings.json".to_string());
    } else if user_dir_exists {
        details.push("User profile".to_string());
    }
    if opencode_chat.is_some() {
        details.push("OpenCode Chat ext".to_string());
    }
    if continue_ext.is_some() {
        details.push("Continue ext".to_string());
    }
    for o in &other_chat_exts {
        details.push(format!("{o} ext"));
    }

    let mut configured_url: Option<String> = None;
    let mut configured_default: Option<String> = None;
    let mut listed_models: Vec<String> = Vec::new();
    let mut warning: Option<String> = None;

    // Inspect OpenCode Chat bridge when installed
    let mut oc_synced = false;
    let mut oc_has_any = false;
    if opencode_chat.is_some() {
        let oc_path_valid = opencode_path_configured
            .as_deref()
            .map(|p| Path::new(p).is_file())
            .unwrap_or(false)
            || opencode_on_path;
        let oc_ed = detect_opencode(home, local, v1_url, models);
        if oc_ed.configured_url.is_some() {
            configured_url = oc_ed.configured_url.clone();
            oc_has_any = true;
        }
        if oc_ed.configured_default_model.is_some() {
            configured_default = oc_ed.configured_default_model.clone();
        }
        listed_models = oc_ed.listed_models.clone();
        if !oc_path_valid {
            if opencode_cli_path.is_some() {
                warning = Some(
                    "OpenCode Chat is installed, but opencode CLI is not on PATH and opencode.path is unset in VSCodium settings.json — click Sync / Configure to set opencode.path automatically.".into(),
                );
            } else {
                warning = Some(
                    "OpenCode Chat is installed, but no opencode CLI executable was found. Install OpenCode or install the Continue extension below.".into(),
                );
            }
        }
        oc_synced = oc_path_valid && oc_ed.status == EditorSyncStatus::Synced;
        if opencode_path_configured.is_some() {
            oc_has_any = true;
        }
    }

    // Inspect Continue bridge when installed
    let mut cont_synced = false;
    let mut cont_has_any = false;
    if continue_ext.is_some() {
        let cont_ed = detect_continue(home, v1_url, models);
        if configured_url.is_none() {
            configured_url = cont_ed.configured_url.clone();
        }
        if listed_models.is_empty() {
            listed_models = cont_ed.listed_models.clone();
        }
        cont_has_any = matches!(
            cont_ed.status,
            EditorSyncStatus::Synced | EditorSyncStatus::OutOfSync
        );
        cont_synced = cont_ed.status == EditorSyncStatus::Synced;
    }

    let status = if !detected {
        EditorSyncStatus::NotDetected
    } else if opencode_chat.is_none() && continue_ext.is_none() {
        EditorSyncStatus::NotConfigured
    } else {
        let all_synced = (opencode_chat.is_none() || oc_synced)
            && (continue_ext.is_none() || cont_synced);
        if all_synced {
            EditorSyncStatus::Synced
        } else if oc_has_any || cont_has_any || opencode_chat.is_some() || continue_ext.is_some() {
            EditorSyncStatus::OutOfSync
        } else {
            EditorSyncStatus::NotConfigured
        }
    };

    let (missing_models, stale_models) =
        if matches!(status, EditorSyncStatus::NotConfigured | EditorSyncStatus::NotDetected) {
            (models.iter().map(|m| m.id.clone()).collect(), Vec::new())
        } else {
            compute_model_diff(models, &listed_models)
        };

    let note = if opencode_chat.is_some() && continue_ext.is_some() {
        Some("Syncs both OpenCode Chat (opencode.path + opencode.jsonc) and Continue (~/.continue/config.json) for VSCodium.".into())
    } else if opencode_chat.is_some() {
        Some("Uses the OpenCode Chat sidebar extension: sets opencode.path in VSCodium settings.json and syncs Basalt models in opencode.jsonc.".into())
    } else if continue_ext.is_some() {
        Some("Uses the Continue sidebar extension: syncs Basalt models into ~/.continue/config.json.".into())
    } else if !other_chat_exts.is_empty() {
        Some(format!(
            "Detected {} in VSCodium (configure its OpenAI-compatible provider to {v1_url}), or click Install Continue / Install OpenCode Chat for automatic Basalt model sync.",
            other_chat_exts.join(", ")
        ))
    } else {
        Some("VSCodium ships no built-in Chat UI (unlike VS Code Copilot Chat). Click 'Install Continue' or 'Install OpenCode Chat' from Open VSX to add a local Basalt chat sidebar.".into())
    };

    let extension_installed = opencode_chat.clone().or_else(|| continue_ext.clone());

    DetectedEditor {
        kind: EditorKind::VsCodium,
        detected,
        detection_details: if details.is_empty() {
            "Not installed".into()
        } else {
            details.join(" + ")
        },
        config_path,
        config_exists,
        status,
        configured_url,
        configured_default_model: configured_default,
        listed_models,
        dynamic_model_discovery: false,
        missing_models,
        stale_models,
        extension_installed,
        vsix_available: None,
        cli_path,
        web_url: None,
        vscodium_exts: VscodiumExtensions {
            opencode_chat,
            continue_ext,
            opencode_cli_path,
            opencode_config_path: Some(oc_cfg_path),
            continue_config_path: Some(cont_cfg_path),
        },
        note,
        warning,
    }
}

fn detect_unsloth_studio(
    home: &Path,
    roaming: &Path,
    local: &Path,
    v1_url: &str,
    models: &[BasaltModelInfo],
) -> DetectedEditor {
    let studio_root = resolve_unsloth_studio_root(home);
    let db_path = studio_root.join("studio.db");
    let config_exists = db_path.is_file();

    let desktop_candidates: Vec<PathBuf> = if cfg!(windows) {
        vec![
            local.join("Unsloth Studio (Desktop)").join("unsloth-studio.exe"),
            local
                .join("Programs")
                .join("Unsloth Studio (Desktop)")
                .join("unsloth-studio.exe"),
            local.join("Programs").join("Unsloth").join("unsloth-studio.exe"),
        ]
    } else if cfg!(target_os = "macos") {
        vec![PathBuf::from("/Applications/Unsloth.app/Contents/MacOS/Unsloth")]
    } else {
        vec![
            home.join(".local").join("bin").join("unsloth-studio"),
            PathBuf::from("/usr/bin/unsloth-studio"),
        ]
    };

    let desktop_exe = desktop_candidates.into_iter().find(|p| p.is_file());
    let venv_cli = if cfg!(windows) {
        studio_root
            .join("unsloth_studio")
            .join("Scripts")
            .join("unsloth.exe")
    } else {
        studio_root
            .join("unsloth_studio")
            .join("bin")
            .join("unsloth")
    };
    let cli_path = desktop_exe
        .clone()
        .or_else(|| if venv_cli.is_file() { Some(venv_cli.clone()) } else { None })
        .or_else(|| find_in_path(&["unsloth-studio.exe", "unsloth.exe", "unsloth"]));

    let shell_dir_exists = if cfg!(windows) {
        local.join("ai.unsloth.studio").is_dir() || roaming.join("ai.unsloth.studio").is_dir()
    } else if cfg!(target_os = "macos") {
        home.join("Library")
            .join("Application Support")
            .join("ai.unsloth.studio")
            .is_dir()
    } else {
        home.join(".config").join("ai.unsloth.studio").is_dir()
            || home
                .join(".local")
                .join("share")
                .join("ai.unsloth.studio")
                .is_dir()
    };

    let web_url = detect_running_unsloth_url(&studio_root);
    let detected = config_exists
        || cli_path.is_some()
        || shell_dir_exists
        || studio_root.join(".unsloth-studio-owned").is_file();

    let mut details = Vec::new();
    if desktop_exe.is_some() || shell_dir_exists {
        details.push("Desktop app");
    } else if cli_path.is_some() {
        details.push("CLI");
    }
    if config_exists {
        details.push("studio.db");
    }
    if web_url.is_some() {
        details.push("Running");
    }

    let mut configured_url = None;
    let mut listed_models = Vec::new();
    let mut detected_provider_type: Option<String> = None;
    let mut warning = None;
    let mut status = if detected {
        EditorSyncStatus::NotConfigured
    } else {
        EditorSyncStatus::NotDetected
    };

    if config_exists {
        match inspect_unsloth_db(&db_path, v1_url) {
            Ok(Some(info)) => {
                configured_url = Some(info.base_url.clone());
                listed_models = info.models.clone();
                detected_provider_type = Some(info.provider_type.clone());
                let (missing, stale) = compute_model_diff(models, &listed_models);
                status = if info.is_enabled
                    && urls_match(Some(&info.base_url), v1_url)
                    && missing.is_empty()
                    && stale.is_empty()
                {
                    EditorSyncStatus::Synced
                } else {
                    EditorSyncStatus::OutOfSync
                };
            }
            Ok(None) => {}
            Err(e) => {
                warning = Some(e);
            }
        }
    }

    if let Some(ref pt) = detected_provider_type {
        details.push(match pt.as_str() {
            "llama_cpp" => "type:llama_cpp",
            "custom" => "type:custom",
            "vllm" => "type:vllm",
            _ => "provider configured",
        });
    }

    let (missing_models, stale_models) =
        if matches!(status, EditorSyncStatus::NotConfigured | EditorSyncStatus::NotDetected) {
            (models.iter().map(|m| m.id.clone()).collect(), Vec::new())
        } else {
            compute_model_diff(models, &listed_models)
        };

    DetectedEditor {
        kind: EditorKind::UnslothStudio,
        detected,
        detection_details: if details.is_empty() {
            "Not installed".into()
        } else {
            details.join(" + ")
        },
        config_path: db_path,
        config_exists,
        status,
        configured_url,
        configured_default_model: None,
        listed_models,
        dynamic_model_discovery: false,
        missing_models,
        stale_models,
        extension_installed: None,
        vsix_available: None,
        cli_path,
        web_url,
        vscodium_exts: VscodiumExtensions::default(),
        note: Some(
            "Registers 'Basalt (Local)' in studio.db (llama_cpp OpenAI /v1 + /props + chat_template_kwargs) with WAL-safe backup. In Unsloth Desktop, reload (Ctrl+R) and click the Cloud ('Connected models') icon in the model picker."
                .into(),
        ),
        warning,
    }
}

fn detect_hermes(
    home: &Path,
    local: &Path,
    v1_url: &str,
    models: &[BasaltModelInfo],
) -> DetectedEditor {
    let local_cfg = local.join("hermes").join("config.yaml");
    let home_cfg = home.join(".hermes").join("config.yaml");
    let config_path = if local_cfg.exists() || !home_cfg.exists() {
        local_cfg
    } else {
        home_cfg
    };
    let config_exists = config_path.exists();
    let local_exe = local.join("hermes").join("bin").join("hermes.exe");
    let cli_path = if local_exe.is_file() {
        Some(local_exe)
    } else {
        find_in_path(&["hermes.exe", "hermes"])
    };
    let detected = config_exists || cli_path.is_some();

    let mut details = Vec::new();
    if cli_path.is_some() {
        details.push("hermes.exe");
    }
    if config_exists {
        details.push("config.yaml");
    }

    let mut configured_url = None;
    let mut configured_default = None;
    let mut listed_models = Vec::new();
    let mut status = if detected {
        EditorSyncStatus::NotConfigured
    } else {
        EditorSyncStatus::NotDetected
    };

    if config_exists {
        if let Ok(raw) = fs::read_to_string(&config_path) {
            let insp = inspect_hermes_yaml(&raw);
            if let Some(def) = insp.model_default {
                configured_default = Some(match insp.model_provider {
                    Some(ref p) if !p.is_empty() => format!("{p}/{def}"),
                    _ => def,
                });
            }
            if insp.has_basalt_provider {
                configured_url = insp.provider_base_url.or(insp.model_base_url);
                listed_models = insp.provider_models;
                let (missing, stale) = compute_model_diff(models, &listed_models);
                status = if urls_match(configured_url.as_deref(), v1_url)
                    && missing.is_empty()
                    && stale.is_empty()
                {
                    EditorSyncStatus::Synced
                } else {
                    EditorSyncStatus::OutOfSync
                };
            }
        }
    }

    let (missing_models, stale_models) = if status == EditorSyncStatus::NotConfigured || status == EditorSyncStatus::NotDetected {
        (models.iter().map(|m| m.id.clone()).collect(), Vec::new())
    } else {
        compute_model_diff(models, &listed_models)
    };

    DetectedEditor {
        kind: EditorKind::HermesAgent,
        detected,
        detection_details: if details.is_empty() { "Not installed".into() } else { details.join(" + ") },
        config_path,
        config_exists,
        status,
        configured_url,
        configured_default_model: configured_default,
        listed_models,
        dynamic_model_discovery: false,
        missing_models,
        stale_models,
        extension_installed: None,
        vsix_available: None,
        cli_path,
        web_url: None,
        vscodium_exts: VscodiumExtensions::default(),
        note: Some("Surgically updates providers.basalt (with x-session-id affinity) while preserving all YAML comments.".into()),
        warning: None,
    }
}

fn detect_continue(home: &Path, v1_url: &str, models: &[BasaltModelInfo]) -> DetectedEditor {
    let config_path = home.join(".continue").join("config.json");
    let config_exists = config_path.exists();
    let detected = config_exists || home.join(".continue").is_dir();

    let mut configured_url = None;
    let mut listed_models = Vec::new();
    let mut status = if detected {
        EditorSyncStatus::NotConfigured
    } else {
        EditorSyncStatus::NotDetected
    };

    if config_exists {
        if let Ok(raw) = fs::read_to_string(&config_path) {
            if let Ok(val) = parse_jsonc(&raw) {
                if let Some(arr) = val.get("models").and_then(|v| v.as_array()) {
                    for item in arr {
                        let title = item.get("title").and_then(|v| v.as_str()).unwrap_or("");
                        let api_base = item.get("apiBase").and_then(|v| v.as_str()).unwrap_or("");
                        let api_key = item.get("apiKey").and_then(|v| v.as_str()).unwrap_or("");
                        if title.starts_with("Basalt:")
                            || api_key == "basalt-local"
                            || urls_match(Some(api_base), v1_url)
                        {
                            if configured_url.is_none() && !api_base.is_empty() {
                                configured_url = Some(api_base.to_string());
                            }
                            if let Some(m) = item.get("model").and_then(|v| v.as_str()) {
                                listed_models.push(m.to_string());
                            }
                        }
                    }
                    if !listed_models.is_empty() {
                        let (missing, stale) = compute_model_diff(models, &listed_models);
                        status = if urls_match(configured_url.as_deref(), v1_url)
                            && missing.is_empty()
                            && stale.is_empty()
                        {
                            EditorSyncStatus::Synced
                        } else {
                            EditorSyncStatus::OutOfSync
                        };
                    }
                }
            }
        }
    }

    let (missing_models, stale_models) = if status == EditorSyncStatus::NotConfigured || status == EditorSyncStatus::NotDetected {
        (models.iter().map(|m| m.id.clone()).collect(), Vec::new())
    } else {
        compute_model_diff(models, &listed_models)
    };

    DetectedEditor {
        kind: EditorKind::ContinueExt,
        detected,
        detection_details: if config_exists { "~/.continue/config.json".into() } else { "Not installed".into() },
        config_path,
        config_exists,
        status,
        configured_url,
        configured_default_model: None,
        listed_models,
        dynamic_model_discovery: false,
        missing_models,
        stale_models,
        extension_installed: None,
        vsix_available: None,
        cli_path: None,
        web_url: None,
        vscodium_exts: VscodiumExtensions::default(),
        note: Some("Syncs Basalt OpenAI-compatible entries in models[] while keeping non-Basalt models and autocomplete intact.".into()),
        warning: None,
    }
}

fn detect_claude_code(home: &Path, base_url: &str, models: &[BasaltModelInfo]) -> DetectedEditor {
    let config_path = home.join(".claude").join("settings.json");
    let config_exists = config_path.exists();
    let cli_path = find_in_path(&["claude.exe", "claude.cmd", "claude"]);
    let detected = config_exists || cli_path.is_some();

    let mut details = Vec::new();
    if cli_path.is_some() {
        details.push("claude.exe");
    }
    if config_exists {
        details.push("~/.claude/settings.json");
    }

    let mut configured_url = None;
    let mut configured_default = None;
    let mut listed_models = Vec::new();
    let mut status = if detected {
        EditorSyncStatus::NotConfigured
    } else {
        EditorSyncStatus::NotDetected
    };

    if config_exists {
        if let Ok(raw) = fs::read_to_string(&config_path) {
            if let Ok(val) = parse_jsonc(&raw) {
                if let Some(env) = val.get("env").and_then(|v| v.as_object()) {
                    if let Some(u) = env.get("ANTHROPIC_BASE_URL").and_then(|v| v.as_str()) {
                        configured_url = Some(u.to_string());
                        for k in [
                            "ANTHROPIC_DEFAULT_SONNET_MODEL",
                            "ANTHROPIC_DEFAULT_OPUS_MODEL",
                            "ANTHROPIC_DEFAULT_HAIKU_MODEL",
                        ] {
                            if let Some(m) = env.get(k).and_then(|v| v.as_str()) {
                                if !m.is_empty() && !listed_models.contains(&m.to_string()) {
                                    listed_models.push(m.to_string());
                                }
                            }
                        }
                        configured_default = val
                            .get("model")
                            .and_then(|v| v.as_str())
                            .map(String::from)
                            .or_else(|| listed_models.first().cloned());

                        let valid_model = listed_models
                            .iter()
                            .any(|m| models.iter().any(|bm| bm.id == *m));
                        status = if urls_match(Some(u), base_url) && (valid_model || models.is_empty()) {
                            EditorSyncStatus::Synced
                        } else {
                            EditorSyncStatus::OutOfSync
                        };
                    }
                }
            }
        }
    }

    DetectedEditor {
        kind: EditorKind::ClaudeCode,
        detected,
        detection_details: if details.is_empty() { "Not installed".into() } else { details.join(" + ") },
        config_path,
        config_exists,
        status,
        configured_url,
        configured_default_model: configured_default,
        listed_models,
        dynamic_model_discovery: false,
        missing_models: Vec::new(),
        stale_models: Vec::new(),
        extension_installed: None,
        vsix_available: None,
        cli_path,
        web_url: None,
        vscodium_exts: VscodiumExtensions::default(),
        note: Some("Basalt natively serves Anthropic /v1/messages + count_tokens + session caching.".into()),
        warning: Some("Configuring Claude Code sets ANTHROPIC_BASE_URL to local Basalt (use 'Remove Basalt' anytime to switch back to Anthropic cloud).".into()),
    }
}

fn detect_codex(home: &Path, v1_url: &str, models: &[BasaltModelInfo]) -> DetectedEditor {
    let config_path = home.join(".codex").join("config.toml");
    let config_exists = config_path.exists();
    let cli_path = find_in_path(&["codex.exe", "codex.cmd", "codex"]);
    let detected = config_exists || cli_path.is_some();

    let mut details = Vec::new();
    if cli_path.is_some() {
        details.push("codex CLI");
    }
    if config_exists {
        details.push("~/.codex/config.toml");
    }

    let mut configured_url = None;
    let mut configured_default = None;
    let mut status = if detected {
        EditorSyncStatus::NotConfigured
    } else {
        EditorSyncStatus::NotDetected
    };

    if config_exists {
        if let Ok(raw) = fs::read_to_string(&config_path) {
            let insp = inspect_codex_toml(&raw);
            configured_default = insp.default_model;
            if insp.has_basalt_provider {
                configured_url = insp.basalt_base_url;
                status = if urls_match(configured_url.as_deref(), v1_url) {
                    EditorSyncStatus::Synced
                } else {
                    EditorSyncStatus::OutOfSync
                };
            }
        }
    }

    let listed_models = if status == EditorSyncStatus::Synced || status == EditorSyncStatus::OutOfSync {
        models.iter().map(|m| m.id.clone()).collect()
    } else {
        Vec::new()
    };

    DetectedEditor {
        kind: EditorKind::CodexCli,
        detected,
        detection_details: if details.is_empty() { "Not installed".into() } else { details.join(" + ") },
        config_path,
        config_exists,
        status,
        configured_url,
        configured_default_model: configured_default,
        listed_models,
        dynamic_model_discovery: true,
        missing_models: Vec::new(),
        stale_models: Vec::new(),
        extension_installed: None,
        vsix_available: None,
        cli_path,
        web_url: None,
        vscodium_exts: VscodiumExtensions::default(),
        note: Some("Registers [model_providers.basalt] using Basalt's native OpenAI Responses API (/v1/responses).".into()),
        warning: None,
    }
}

