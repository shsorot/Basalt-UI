use super::detect::urls_match;
use super::patch::{
    jsonc_remove_path, jsonc_upsert_path, parse_jsonc, patch_codex_toml, patch_hermes_yaml,
    remove_codex_basalt_toml, remove_hermes_basalt_yaml,
};
use super::unsloth::{remove_unsloth_basalt_provider, upsert_unsloth_basalt_provider};
#[cfg(test)]
use super::patch::{inspect_codex_toml, inspect_hermes_yaml};
#[cfg(test)]
use super::{
    detect_editors, extract_basalt_models, BasaltModelInfo, EditorSyncStatus, VscodiumExtensions,
};
use super::{normalize_base_url, openai_v1_url, ConfigureOptions, DetectedEditor, EditorKind};
use chrono::Local;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// ============================================================================
// Backup & Editor Configuration Writers
// ============================================================================

fn backup_editor_config(basalt_root: &Path, kind: EditorKind, config_path: &Path) -> Result<Option<PathBuf>, String> {
    if !config_path.exists() {
        return Ok(None);
    }
    let dir = basalt_root.join("backups").join("editors");
    fs::create_dir_all(&dir).map_err(|e| format!("Cannot create backup folder: {e}"))?;
    let ts = Local::now().format("%Y%m%d-%H%M%S");
    let ext = config_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("cfg");
    let dest = dir.join(format!("{}-{ts}.{ext}.bak", kind.slug()));
    fs::copy(config_path, &dest).map_err(|e| format!("Backup copy failed: {e}"))?;
    Ok(Some(dest))
}

fn ensure_parent_dir(path: &Path) -> Result<(), String> {
    if let Some(p) = path.parent() {
        fs::create_dir_all(p).map_err(|e| format!("Cannot create {}: {e}", p.display()))?;
    }
    Ok(())
}

fn write_opencode_config(
    basalt_root: &Path,
    config_path: &Path,
    opts: &ConfigureOptions,
    v1_url: &str,
    api_key: &str,
    default_id: &str,
) -> Result<(), String> {
    ensure_parent_dir(config_path)?;
    let _bak = backup_editor_config(basalt_root, EditorKind::OpenCode, config_path)?;
    let existing = fs::read_to_string(config_path).unwrap_or_default();

    let parsed_existing = parse_jsonc(&existing).ok();
    let existing_models = parsed_existing
        .as_ref()
        .and_then(|v| v.get("providers"))
        .and_then(|p| p.get("basalt"))
        .and_then(|b| b.get("models"))
        .and_then(|m| m.as_object());

    let mut models_map = Map::new();
    for m in &opts.models {
        // Preserve user-customized display name if already present
        let nice_name = existing_models
            .and_then(|em| em.get(&m.id))
            .and_then(|entry| entry.get("name"))
            .and_then(|n| n.as_str())
            .map(String::from)
            .unwrap_or_else(|| format!("{} ({})", m.id, m.ctx_label()));
        let inputs = if m.supports_vision {
            json!(["text", "image"])
        } else {
            json!(["text"])
        };
        let efforts = if m.family == "qwen4" {
            json!(["low", "high", "xhigh"])
        } else {
            json!(["low", "high"])
        };
        models_map.insert(
            m.id.clone(),
            json!({
                "modelID": m.id,
                "name": nice_name,
                "family": m.family,
                "capabilities": {
                    "tools": m.supports_tools,
                    "input": inputs,
                    "output": ["text"],
                    "reasoning": {
                        "supported": true,
                        "effort": efforts
                    }
                },
                "compatibility": {
                    "reasoningField": "reasoning_content"
                },
                "limit": {
                    "context": m.max_context,
                    "output": m.max_output
                },
                "cost": {
                    "input": 0,
                    "output": 0
                }
            }),
        );
    }

    let basalt_provider = json!({
        "name": "Basalt (Local)",
        "package": "@opencode/ai/providers/openai-compatible",
        "settings": {
            "baseURL": v1_url,
            "apiKey": api_key,
            "headerTimeout": 600000,
            "chunkTimeout": false
        },
        "models": Value::Object(models_map)
    });

    let mut updated = jsonc_upsert_path(&existing, &["providers", "basalt"], &basalt_provider)?;
    if opts.set_as_default {
        updated = jsonc_upsert_path(&updated, &["model"], &json!(format!("basalt/{default_id}")))?;
    }
    fs::write(config_path, updated).map_err(|e| format!("Write failed: {e}"))?;
    Ok(())
}

fn write_continue_config(
    basalt_root: &Path,
    config_path: &Path,
    opts: &ConfigureOptions,
    v1_url: &str,
    api_key: &str,
) -> Result<(), String> {
    ensure_parent_dir(config_path)?;
    let _bak = backup_editor_config(basalt_root, EditorKind::ContinueExt, config_path)?;
    let existing = fs::read_to_string(config_path).unwrap_or_default();

    let parsed = if existing.trim().is_empty() {
        json!({ "models": [] })
    } else {
        parse_jsonc(&existing)?
    };
    let mut preserved: Vec<Value> = parsed
        .get("models")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|item| {
            let title = item.get("title").and_then(|v| v.as_str()).unwrap_or("");
            let api_base = item.get("apiBase").and_then(|v| v.as_str()).unwrap_or("");
            let k = item.get("apiKey").and_then(|v| v.as_str()).unwrap_or("");
            !(title.starts_with("Basalt:") || k == "basalt-local" || urls_match(Some(api_base), v1_url))
        })
        .collect();

    for m in &opts.models {
        preserved.push(json!({
            "title": m.display_name(),
            "provider": "openai",
            "model": m.id,
            "apiBase": v1_url,
            "apiKey": api_key,
            "contextLength": m.max_context,
            "useLegacyCompletionsEndpoint": false
        }));
    }

    let updated = jsonc_upsert_path(&existing, &["models"], &Value::Array(preserved))?;
    fs::write(config_path, updated).map_err(|e| format!("Write failed: {e}"))?;
    Ok(())
}

pub fn configure_editor(
    basalt_root: &Path,
    editor: &DetectedEditor,
    opts: &ConfigureOptions,
) -> Result<String, String> {
    if opts.models.is_empty() {
        return Err("No Basalt models selected to configure.".into());
    }

    let norm_base = normalize_base_url(&opts.base_url);
    let v1_url = openai_v1_url(&norm_base);
    let api_key = if opts.api_key.trim().is_empty() {
        "basalt-local"
    } else {
        opts.api_key.trim()
    };
    let default_id = opts
        .default_model
        .clone()
        .or_else(|| opts.models.first().map(|m| m.id.clone()))
        .unwrap();

    if editor.kind == EditorKind::OpenCode {
        write_opencode_config(basalt_root, &editor.config_path, opts, &v1_url, api_key, &default_id)?;
        return Ok(format!(
            "OpenCode configured with {} Basalt model(s) (backup saved).",
            opts.models.len()
        ));
    }

    if editor.kind == EditorKind::ContinueExt {
        write_continue_config(basalt_root, &editor.config_path, opts, &v1_url, api_key)?;
        return Ok(format!(
            "Continue configured with {} Basalt model(s) (backup saved).",
            opts.models.len()
        ));
    }

    if editor.kind == EditorKind::VsCodium {
        let mut steps = Vec::new();
        let exts = &editor.vscodium_exts;

        if exts.opencode_chat.is_some() {
            if let Some(cli) = &exts.opencode_cli_path {
                ensure_parent_dir(&editor.config_path)?;
                let _bak = backup_editor_config(basalt_root, editor.kind, &editor.config_path)?;
                let existing = fs::read_to_string(&editor.config_path).unwrap_or_default();
                let updated = jsonc_upsert_path(
                    &existing,
                    &["opencode.path"],
                    &json!(cli.display().to_string()),
                )?;
                fs::write(&editor.config_path, updated).map_err(|e| format!("Write failed: {e}"))?;
                steps.push("opencode.path set in VSCodium settings.json".to_string());
            }
            if let Some(oc_cfg) = &exts.opencode_config_path {
                write_opencode_config(basalt_root, oc_cfg, opts, &v1_url, api_key, &default_id)?;
                steps.push(format!("OpenCode synced ({} model(s))", opts.models.len()));
            }
            if let Some(cli) = &exts.opencode_cli_path {
                let _ = reload_opencode(cli);
            }
        }

        if exts.continue_ext.is_some() {
            if let Some(cont_cfg) = &exts.continue_config_path {
                write_continue_config(basalt_root, cont_cfg, opts, &v1_url, api_key)?;
                steps.push(format!("Continue synced ({} model(s))", opts.models.len()));
            }
        }

        if steps.is_empty() {
            if let Some(cont_cfg) = &exts.continue_config_path {
                write_continue_config(basalt_root, cont_cfg, opts, &v1_url, api_key)?;
            }
            return Ok(format!(
                "Pre-synced Continue config with {} Basalt model(s). Click 'Install Continue' or 'Install OpenCode Chat' to add a Chat sidebar to VSCodium.",
                opts.models.len()
            ));
        }

        return Ok(format!("VSCodium configured: {}.", steps.join(" + ")));
    }

    if editor.kind == EditorKind::UnslothStudio {
        return upsert_unsloth_basalt_provider(basalt_root, &editor.config_path, opts);
    }

    ensure_parent_dir(&editor.config_path)?;
    let _bak = backup_editor_config(basalt_root, editor.kind, &editor.config_path)?;
    let existing = fs::read_to_string(&editor.config_path).unwrap_or_default();

    match editor.kind {
        EditorKind::OpenCode
        | EditorKind::ContinueExt
        | EditorKind::VsCodium
        | EditorKind::UnslothStudio => unreachable!(),

        EditorKind::Zed => {
            let parsed_existing = parse_jsonc(&existing).ok();
            let mut prev_names: HashMap<String, String> = HashMap::new();
            if let Some(arr) = parsed_existing
                .as_ref()
                .and_then(|v| v.get("language_models"))
                .and_then(|lm| lm.get("llama.cpp"))
                .and_then(|lc| lc.get("available_models"))
                .and_then(|a| a.as_array())
            {
                for item in arr {
                    if let (Some(n), Some(dn)) = (
                        item.get("name").and_then(|v| v.as_str()),
                        item.get("display_name").and_then(|v| v.as_str()),
                    ) {
                        prev_names.insert(n.to_string(), dn.to_string());
                    }
                }
            }

            let avail: Vec<Value> = opts
                .models
                .iter()
                .map(|m| {
                    let display = prev_names
                        .get(&m.id)
                        .cloned()
                        .unwrap_or_else(|| m.display_name());
                    json!({
                        "name": m.id,
                        "display_name": display,
                        "max_tokens": m.max_context,
                        "supports_tools": m.supports_tools,
                        "supports_images": m.supports_vision
                    })
                })
                .collect();

            let llamacpp_cfg = json!({
                "api_url": norm_base,
                "auto_discover": false,
                "available_models": avail
            });

            let mut updated = jsonc_upsert_path(&existing, &["language_models", "llama.cpp"], &llamacpp_cfg)?;
            if opts.set_as_default {
                let model_ref = json!({ "provider": "llama.cpp", "model": default_id });
                for field in [
                    "default_model",
                    "inline_assistant_model",
                    "commit_message_model",
                    "thread_summary_model",
                ] {
                    updated = jsonc_upsert_path(&updated, &["agent", field], &model_ref)?;
                }
            }
            fs::write(&editor.config_path, updated).map_err(|e| format!("Write failed: {e}"))?;
            Ok(format!(
                "Zed configured with {} Basalt model(s) (backup saved).",
                opts.models.len()
            ))
        }

        EditorKind::VsCode
        | EditorKind::VsCodeInsiders
        | EditorKind::Cursor
        | EditorKind::Windsurf => {
            let max_out = opts.models.iter().map(|m| m.max_output).max().unwrap_or(32_768);
            let mut updated = jsonc_upsert_path(&existing, &["basalt-copilot.serverUrl"], &json!(norm_base))?;
            updated = jsonc_upsert_path(&updated, &["basalt-copilot.maxOutputTokens"], &json!(max_out))?;
            updated = jsonc_upsert_path(&updated, &["basalt-copilot.requestTimeoutMs"], &json!(600_000))?;
            updated = jsonc_upsert_path(&updated, &["basalt-copilot.enableToolCalling"], &json!(true))?;
            updated = jsonc_upsert_path(&updated, &["basalt-copilot.showThinking"], &json!(true))?;
            fs::write(&editor.config_path, updated).map_err(|e| format!("Write failed: {e}"))?;

            if editor.extension_installed.is_none() {
                if let (Some(cli), Some(vsix)) = (&editor.cli_path, &editor.vsix_available) {
                    let ext_msg = install_vscode_extension(cli, vsix)?;
                    return Ok(format!(
                        "{} settings updated + extension installed ({ext_msg}).",
                        editor.kind.display_name()
                    ));
                }
            }
            Ok(format!(
                "{} settings updated for Basalt ({norm_base}, backup saved).",
                editor.kind.display_name()
            ))
        }

        EditorKind::HermesAgent => {
            let updated = patch_hermes_yaml(&existing, opts);
            fs::write(&editor.config_path, updated).map_err(|e| format!("Write failed: {e}"))?;
            Ok(format!(
                "Hermes Agent config.yaml updated with {} Basalt model(s) (backup saved).",
                opts.models.len()
            ))
        }

        EditorKind::ClaudeCode => {
            let mut updated = jsonc_upsert_path(&existing, &["env", "ANTHROPIC_BASE_URL"], &json!(norm_base))?;
            updated = jsonc_upsert_path(&updated, &["env", "ANTHROPIC_AUTH_TOKEN"], &json!(api_key))?;
            updated = jsonc_upsert_path(
                &updated,
                &["env", "ANTHROPIC_DEFAULT_SONNET_MODEL"],
                &json!(default_id),
            )?;
            updated = jsonc_upsert_path(
                &updated,
                &["env", "ANTHROPIC_DEFAULT_OPUS_MODEL"],
                &json!(default_id),
            )?;
            updated = jsonc_upsert_path(
                &updated,
                &["env", "ANTHROPIC_DEFAULT_HAIKU_MODEL"],
                &json!(default_id),
            )?;
            if opts.set_as_default {
                updated = jsonc_upsert_path(&updated, &["model"], &json!(default_id))?;
            }
            fs::write(&editor.config_path, updated).map_err(|e| format!("Write failed: {e}"))?;
            Ok(format!(
                "Claude Code configured for local Basalt ({norm_base}, default: {default_id})."
            ))
        }

        EditorKind::CodexCli => {
            let updated = patch_codex_toml(&existing, opts);
            fs::write(&editor.config_path, updated).map_err(|e| format!("Write failed: {e}"))?;
            Ok(format!(
                "Codex CLI configured with [model_providers.basalt] ({v1_url})."
            ))
        }
    }
}

pub fn remove_basalt_from_editor(
    basalt_root: &Path,
    editor: &DetectedEditor,
    base_url: &str,
) -> Result<String, String> {
    if editor.kind == EditorKind::UnslothStudio {
        return remove_unsloth_basalt_provider(basalt_root, &editor.config_path, base_url);
    }
    if !editor.config_path.exists() {
        return Ok("Config file does not exist.".into());
    }
    let _bak = backup_editor_config(basalt_root, editor.kind, &editor.config_path)?;
    let existing = fs::read_to_string(&editor.config_path).map_err(|e| e.to_string())?;
    let v1_url = openai_v1_url(base_url);

    match editor.kind {
        EditorKind::UnslothStudio => unreachable!(),
        EditorKind::OpenCode => {
            let (updated, removed) = jsonc_remove_path(&existing, &["providers", "basalt"])?;
            if removed {
                fs::write(&editor.config_path, updated).map_err(|e| e.to_string())?;
                Ok("Removed Basalt provider from OpenCode (backup saved).".into())
            } else {
                Ok("OpenCode had no Basalt provider entry.".into())
            }
        }
        EditorKind::Zed => {
            let (updated, removed) = jsonc_remove_path(&existing, &["language_models", "llama.cpp"])?;
            if removed {
                fs::write(&editor.config_path, updated).map_err(|e| e.to_string())?;
                Ok("Removed llama.cpp (Basalt) provider from Zed (backup saved).".into())
            } else {
                Ok("Zed had no llama.cpp provider entry.".into())
            }
        }
        EditorKind::VsCodium => {
            let mut updated = existing;
            let mut count = 0;
            for key in [
                "opencode.path",
                "basalt-copilot.serverUrl",
                "basalt-copilot.maxOutputTokens",
                "basalt-copilot.requestTimeoutMs",
                "basalt-copilot.enableToolCalling",
                "basalt-copilot.showThinking",
            ] {
                let (next, rem) = jsonc_remove_path(&updated, &[key])?;
                updated = next;
                if rem {
                    count += 1;
                }
            }
            if count > 0 {
                fs::write(&editor.config_path, updated).map_err(|e| e.to_string())?;
                Ok(format!(
                    "Removed {count} Basalt/OpenCode setting(s) from VSCodium settings.json (backup saved)."
                ))
            } else {
                Ok("No explicit Basalt/OpenCode settings found in VSCodium settings.json.".into())
            }
        }
        EditorKind::VsCode
        | EditorKind::VsCodeInsiders
        | EditorKind::Cursor
        | EditorKind::Windsurf => {
            let mut updated = existing;
            let mut count = 0;
            for key in [
                "basalt-copilot.serverUrl",
                "basalt-copilot.maxOutputTokens",
                "basalt-copilot.requestTimeoutMs",
                "basalt-copilot.enableToolCalling",
                "basalt-copilot.showThinking",
            ] {
                let (next, rem) = jsonc_remove_path(&updated, &[key])?;
                updated = next;
                if rem {
                    count += 1;
                }
            }
            if count > 0 {
                fs::write(&editor.config_path, updated).map_err(|e| e.to_string())?;
                Ok(format!("Removed {count} Basalt setting(s) from {}.", editor.kind.display_name()))
            } else {
                Ok("No explicit basalt-copilot.* settings found in settings.json.".into())
            }
        }
        EditorKind::HermesAgent => {
            let (updated, removed) = remove_hermes_basalt_yaml(&existing);
            if removed {
                fs::write(&editor.config_path, updated).map_err(|e| e.to_string())?;
                Ok("Removed providers.basalt from Hermes config.yaml (backup saved).".into())
            } else {
                Ok("Hermes had no providers.basalt entry.".into())
            }
        }
        EditorKind::ContinueExt => {
            let parsed = parse_jsonc(&existing)?;
            let orig = parsed
                .get("models")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let filtered: Vec<Value> = orig
                .iter()
                .filter(|item| {
                    let title = item.get("title").and_then(|v| v.as_str()).unwrap_or("");
                    let api_base = item.get("apiBase").and_then(|v| v.as_str()).unwrap_or("");
                    let k = item.get("apiKey").and_then(|v| v.as_str()).unwrap_or("");
                    !(title.starts_with("Basalt:") || k == "basalt-local" || urls_match(Some(api_base), &v1_url))
                })
                .cloned()
                .collect();
            let removed_n = orig.len().saturating_sub(filtered.len());
            if removed_n > 0 {
                let updated = jsonc_upsert_path(&existing, &["models"], &Value::Array(filtered))?;
                fs::write(&editor.config_path, updated).map_err(|e| e.to_string())?;
                Ok(format!("Removed {removed_n} Basalt model(s) from Continue."))
            } else {
                Ok("Continue had no Basalt model entries.".into())
            }
        }
        EditorKind::ClaudeCode => {
            let mut updated = existing;
            let mut count = 0;
            for k in [
                "ANTHROPIC_BASE_URL",
                "ANTHROPIC_AUTH_TOKEN",
                "ANTHROPIC_DEFAULT_SONNET_MODEL",
                "ANTHROPIC_DEFAULT_OPUS_MODEL",
                "ANTHROPIC_DEFAULT_HAIKU_MODEL",
            ] {
                let (next, rem) = jsonc_remove_path(&updated, &["env", k])?;
                updated = next;
                if rem {
                    count += 1;
                }
            }
            if count > 0 {
                fs::write(&editor.config_path, updated).map_err(|e| e.to_string())?;
                Ok("Reverted Claude Code to default Anthropic endpoint (backup saved).".into())
            } else {
                Ok("Claude Code had no Basalt env overrides.".into())
            }
        }
        EditorKind::CodexCli => {
            let (updated, removed) = remove_codex_basalt_toml(&existing);
            if removed {
                fs::write(&editor.config_path, updated).map_err(|e| e.to_string())?;
                Ok("Removed [model_providers.basalt] from Codex config.toml.".into())
            } else {
                Ok("Codex config.toml had no Basalt provider.".into())
            }
        }
    }
}

fn run_vscode_cli_install(cli: &Path, target: &str, force: bool) -> Result<String, String> {
    #[cfg(windows)]
    let mut cmd = if cli
        .extension()
        .and_then(|s| s.to_str())
        .map(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
        .unwrap_or(false)
    {
        let mut c = Command::new("cmd");
        let force_flag = if force { " --force" } else { "" };
        c.raw_arg(format!(
            "/C \"\"{}\" --install-extension \"{}\"{force_flag}\"",
            cli.display(),
            target
        ));
        c
    } else {
        let mut c = Command::new(cli);
        c.args(["--install-extension", target]);
        if force {
            c.arg("--force");
        }
        c
    };

    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = Command::new(cli);
        c.args(["--install-extension", target]);
        if force {
            c.arg("--force");
        }
        c
    };

    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let out = cmd.output().map_err(|e| format!("Failed to invoke editor CLI: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if out.status.success() {
        Ok(if stdout.is_empty() {
            "installed".into()
        } else {
            stdout.lines().last().unwrap_or("installed").to_string()
        })
    } else {
        Err(format!(
            "Extension install failed: {}",
            if stderr.is_empty() { stdout } else { stderr }
        ))
    }
}

pub fn install_vscode_extension(cli: &Path, vsix: &Path) -> Result<String, String> {
    run_vscode_cli_install(cli, &vsix.display().to_string(), true)
}

pub fn install_openvsx_extension(cli: &Path, extension_id: &str) -> Result<String, String> {
    run_vscode_cli_install(cli, extension_id, false)
}

pub fn reload_opencode(cli: &Path) -> Result<String, String> {
    let mut cmd = Command::new(cli);
    cmd.arg("reload");
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output().map_err(|e| format!("Failed to invoke opencode-cli: {e}"))?;
    let msg = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if out.status.success() {
        Ok(if msg.is_empty() { "OpenCode reloaded.".into() } else { msg })
    } else {
        Err(if err.is_empty() { msg } else { err })
    }
}

pub fn reveal_in_explorer(path: &Path) {
    #[cfg(windows)]
    {
        let mut cmd = Command::new("explorer.exe");
        if path.exists() {
            cmd.arg(format!("/select,{}", path.display()));
        } else if let Some(parent) = path.parent() {
            cmd.arg(parent);
        }
        let _ = cmd.spawn();
    }
    #[cfg(not(windows))]
    {
        if let Some(parent) = path.parent() {
            let _ = Command::new("xdg-open").arg(parent).spawn();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("basalt_editors_test_{tag}_{nanos}"));
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn sample_models() -> Vec<BasaltModelInfo> {
        vec![
            BasaltModelInfo {
                id: "Qwen4-35B-A3B".into(),
                model_path: "models/Qwen4-35B-A3B-NVFP4.basalt".into(),
                max_context: 1_048_576,
                max_output: 32_768,
                supports_vision: true,
                supports_tools: true,
                reasoning_effort: Some("high".into()),
                family: "qwen4".into(),
                kv: "nvfp4".into(),
                loaded: true,
            },
            BasaltModelInfo {
                id: "Qwen3.8-27B-NVFP4".into(),
                model_path: "models/Qwen3.8-27B-NVFP4.basalt".into(),
                max_context: 262_144,
                max_output: 32_768,
                supports_vision: true,
                supports_tools: true,
                reasoning_effort: Some("high".into()),
                family: "qwen3.8".into(),
                kv: "fp16".into(),
                loaded: false,
            },
        ]
    }

    #[test]
    fn strip_jsonc_preserves_urls_and_handles_comments_and_trailing_commas() {
        let raw = r#"{
  // top-level comment
  "baseURL": "http://127.0.0.1:8080/v1", // inline comment
  /* block
     comment */
  "items": [1, 2,],
}"#;
        let v = parse_jsonc(raw).expect("parse jsonc");
        assert_eq!(v["baseURL"], "http://127.0.0.1:8080/v1");
        assert_eq!(v["items"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn jsonc_upsert_and_remove_preserve_comments_and_unrelated_keys() {
        let orig = r#"{
  // Keep this user comment intact!
  "mcp": {
    "example_server": { "token": "keep-untouched" } // inline trailing comment
  },
  "providers": {
    "other_local": {
      "settings": { "baseURL": "http://127.0.0.1:8081/v1" }
    }
  }
}
"#;
        let updated = jsonc_upsert_path(
            orig,
            &["providers", "basalt"],
            &json!({ "settings": { "baseURL": "http://127.0.0.1:8080/v1" } }),
        )
        .expect("upsert providers.basalt");
        assert!(updated.contains("// Keep this user comment intact!"));
        assert!(updated.contains("// inline trailing comment"));
        assert!(updated.contains("keep-untouched"));
        let parsed = parse_jsonc(&updated).unwrap();
        assert_eq!(parsed["providers"]["basalt"]["settings"]["baseURL"], "http://127.0.0.1:8080/v1");
        assert_eq!(parsed["providers"]["other_local"]["settings"]["baseURL"], "http://127.0.0.1:8081/v1");

        // Replace existing basalt key cleanly
        let replaced = jsonc_upsert_path(
            &updated,
            &["providers", "basalt"],
            &json!({ "settings": { "baseURL": "http://127.0.0.1:9090/v1" } }),
        )
        .expect("replace providers.basalt");
        assert!(replaced.contains("// Keep this user comment intact!"));
        let parsed2 = parse_jsonc(&replaced).unwrap();
        assert_eq!(parsed2["providers"]["basalt"]["settings"]["baseURL"], "http://127.0.0.1:9090/v1");

        // Remove basalt cleanly
        let (removed, did_remove) = jsonc_remove_path(&replaced, &["providers", "basalt"]).expect("remove");
        assert!(did_remove);
        assert!(removed.contains("// Keep this user comment intact!"));
        let parsed3 = parse_jsonc(&removed).unwrap();
        assert!(parsed3["providers"].get("basalt").is_none());
        assert!(parsed3["providers"].get("other_local").is_some());
    }

    #[test]
    fn jsonc_upsert_handles_missing_parent_with_inline_comment_on_last_key() {
        let orig = r#"{
  "theme": "dark" // trailing comment before close
}
"#;
        let updated = jsonc_upsert_path(orig, &["env", "ANTHROPIC_BASE_URL"], &json!("http://127.0.0.1:8080"))
            .expect("upsert nested");
        let parsed = parse_jsonc(&updated).unwrap();
        assert_eq!(parsed["theme"], "dark");
        assert_eq!(parsed["env"]["ANTHROPIC_BASE_URL"], "http://127.0.0.1:8080");
        assert!(updated.contains("// trailing comment before close"));
    }

    #[test]
    fn configure_opencode_zed_continue_claude_hermes_codex_roundtrip() {
        let root = temp_dir("roundtrip");
        let models = sample_models();
        let opts = ConfigureOptions {
            base_url: "http://127.0.0.1:8080".into(),
            models: models.clone(),
            default_model: Some("Qwen4-35B-A3B".into()),
            set_as_default: true,
            api_key: "basalt-local".into(),
        };

        // 1. OpenCode
        let oc_path = root.join("opencode.jsonc");
        fs::write(&oc_path, "{\n  // safety rules\n  \"providers\": { \"other_local\": {} }\n}\n").unwrap();
        let oc_ed = DetectedEditor {
            kind: EditorKind::OpenCode,
            detected: true,
            detection_details: String::new(),
            config_path: oc_path.clone(),
            config_exists: true,
            status: EditorSyncStatus::NotConfigured,
            configured_url: None,
            configured_default_model: None,
            listed_models: vec![],
            dynamic_model_discovery: false,
            missing_models: vec![],
            stale_models: vec![],
            extension_installed: None,
            vsix_available: None,
            cli_path: None,
            web_url: None,
            vscodium_exts: VscodiumExtensions::default(),
            note: None,
            warning: None,
        };
        configure_editor(&root, &oc_ed, &opts).expect("configure opencode");
        let oc_txt = fs::read_to_string(&oc_path).unwrap();
        assert!(oc_txt.contains("// safety rules"));
        let oc_val = parse_jsonc(&oc_txt).unwrap();
        assert_eq!(oc_val["model"], "basalt/Qwen4-35B-A3B");
        assert!(oc_val["providers"]["basalt"]["models"].get("Qwen3.8-27B-NVFP4").is_some());
        assert!(oc_val["providers"].get("other_local").is_some());

        // 2. Zed
        let zed_path = root.join("zed_settings.json");
        fs::write(&zed_path, "{\n  \"theme\": \"dark\",\n  \"language_models\": { \"openai_compatible\": { \"custom-local\": {} } }\n}\n").unwrap();
        let mut zed_ed = oc_ed.clone();
        zed_ed.kind = EditorKind::Zed;
        zed_ed.config_path = zed_path.clone();
        configure_editor(&root, &zed_ed, &opts).expect("configure zed");
        let zed_val = parse_jsonc(&fs::read_to_string(&zed_path).unwrap()).unwrap();
        assert_eq!(zed_val["language_models"]["llama.cpp"]["api_url"], "http://127.0.0.1:8080");
        assert_eq!(zed_val["language_models"]["llama.cpp"]["available_models"].as_array().unwrap().len(), 2);
        assert!(zed_val["language_models"]["openai_compatible"].get("custom-local").is_some());
        assert_eq!(zed_val["agent"]["default_model"]["model"], "Qwen4-35B-A3B");

        // 3. Hermes YAML
        let hermes_path = root.join("hermes.yaml");
        fs::write(
            &hermes_path,
            "# Hermes comment\nmodel:\n  default: \"OldModel\"\n  provider: \"basalt\"\n  base_url: \"http://127.0.0.1:8080/v1\"\n\nproviders:\n  basalt:\n    base_url: \"http://127.0.0.1:8080/v1\"\n    models:\n      - OldModel\n  other:\n    base_url: \"https://example.com\"\n",
        )
        .unwrap();
        let mut hermes_ed = oc_ed.clone();
        hermes_ed.kind = EditorKind::HermesAgent;
        hermes_ed.config_path = hermes_path.clone();
        configure_editor(&root, &hermes_ed, &opts).expect("configure hermes");
        let hy = fs::read_to_string(&hermes_path).unwrap();
        assert!(hy.contains("# Hermes comment"));
        assert!(hy.contains("other:"));
        let insp = inspect_hermes_yaml(&hy);
        assert_eq!(insp.provider_models, vec!["Qwen4-35B-A3B", "Qwen3.8-27B-NVFP4"]);
        assert_eq!(insp.model_default.as_deref(), Some("Qwen4-35B-A3B"));

        // 4. Continue
        let cont_path = root.join("continue.json");
        fs::write(&cont_path, "{\n  \"models\": [{ \"title\": \"Cloud GPT\", \"provider\": \"openai\", \"model\": \"gpt-5\" }]\n}\n").unwrap();
        let mut cont_ed = oc_ed.clone();
        cont_ed.kind = EditorKind::ContinueExt;
        cont_ed.config_path = cont_path.clone();
        configure_editor(&root, &cont_ed, &opts).expect("configure continue");
        let cont_val = parse_jsonc(&fs::read_to_string(&cont_path).unwrap()).unwrap();
        assert_eq!(cont_val["models"].as_array().unwrap().len(), 3); // 1 cloud + 2 basalt
        remove_basalt_from_editor(&root, &cont_ed, "http://127.0.0.1:8080").unwrap();
        let cont_after = parse_jsonc(&fs::read_to_string(&cont_path).unwrap()).unwrap();
        assert_eq!(cont_after["models"].as_array().unwrap().len(), 1);

        // 5. Claude Code
        let claude_path = root.join("claude.json");
        fs::write(&claude_path, "{\n  \"theme\": \"dark\"\n}\n").unwrap();
        let mut claude_ed = oc_ed.clone();
        claude_ed.kind = EditorKind::ClaudeCode;
        claude_ed.config_path = claude_path.clone();
        configure_editor(&root, &claude_ed, &opts).expect("configure claude");
        let claude_val = parse_jsonc(&fs::read_to_string(&claude_path).unwrap()).unwrap();
        assert_eq!(claude_val["env"]["ANTHROPIC_BASE_URL"], "http://127.0.0.1:8080");
        remove_basalt_from_editor(&root, &claude_ed, "http://127.0.0.1:8080").unwrap();
        let claude_after = parse_jsonc(&fs::read_to_string(&claude_path).unwrap()).unwrap();
        assert!(claude_after["env"].get("ANTHROPIC_BASE_URL").is_none());

        // 6. Codex TOML
        let codex_path = root.join("codex.toml");
        fs::write(&codex_path, "# keep comment\n[features]\nfoo = true\n").unwrap();
        let mut codex_ed = oc_ed.clone();
        codex_ed.kind = EditorKind::CodexCli;
        codex_ed.config_path = codex_path.clone();
        configure_editor(&root, &codex_ed, &opts).expect("configure codex");
        let codex_txt = fs::read_to_string(&codex_path).unwrap();
        assert!(codex_txt.contains("# keep comment"));
        assert!(codex_txt.contains("[model_providers.basalt]"));
        let ci = inspect_codex_toml(&codex_txt);
        assert!(ci.has_basalt_provider);
        assert_eq!(ci.model_provider.as_deref(), Some("basalt"));

        // 7. VSCodium (OpenCode Chat + Continue Open VSX bridges)
        let codium_path = root.join("vscodium_settings.json");
        let codium_oc_cfg = root.join("vscodium_opencode.jsonc");
        let codium_cont_cfg = root.join("vscodium_continue.json");
        let fake_oc_cli = root.join("opencode-cli.exe");
        fs::write(&codium_path, "{\n  // keep VSCodium comment\n  \"editor.fontSize\": 14,\n  \"basalt-copilot.serverUrl\": \"http://old\"\n}\n").unwrap();
        fs::write(&codium_oc_cfg, "{\n  // keep OC comment\n  \"providers\": {}\n}\n").unwrap();
        fs::write(&codium_cont_cfg, "{\n  \"models\": [{ \"title\": \"Cloud\", \"provider\": \"openai\", \"model\": \"gpt-5\" }]\n}\n").unwrap();
        let mut codium_ed = oc_ed.clone();
        codium_ed.kind = EditorKind::VsCodium;
        codium_ed.config_path = codium_path.clone();
        codium_ed.vscodium_exts = VscodiumExtensions {
            opencode_chat: Some("kwickramasekara.opencode-chat-unofficial-2.11.0".into()),
            continue_ext: Some("continue.continue-1.0.0".into()),
            opencode_cli_path: Some(fake_oc_cli.clone()),
            opencode_config_path: Some(codium_oc_cfg.clone()),
            continue_config_path: Some(codium_cont_cfg.clone()),
        };
        configure_editor(&root, &codium_ed, &opts).expect("configure vscodium");
        let codium_txt = fs::read_to_string(&codium_path).unwrap();
        assert!(codium_txt.contains("// keep VSCodium comment"));
        let codium_val = parse_jsonc(&codium_txt).unwrap();
        assert_eq!(codium_val["opencode.path"], fake_oc_cli.display().to_string());
        assert_eq!(codium_val["editor.fontSize"], 14);
        let codium_oc_val = parse_jsonc(&fs::read_to_string(&codium_oc_cfg).unwrap()).unwrap();
        assert!(codium_oc_val["providers"]["basalt"]["models"].get("Qwen4-35B-A3B").is_some());
        let codium_cont_val = parse_jsonc(&fs::read_to_string(&codium_cont_cfg).unwrap()).unwrap();
        assert_eq!(codium_cont_val["models"].as_array().unwrap().len(), 3);

        remove_basalt_from_editor(&root, &codium_ed, "http://127.0.0.1:8080").unwrap();
        let codium_after = parse_jsonc(&fs::read_to_string(&codium_path).unwrap()).unwrap();
        assert!(codium_after.get("opencode.path").is_none());
        assert!(codium_after.get("basalt-copilot.serverUrl").is_none());
        assert_eq!(codium_after["editor.fontSize"], 14);

        // Verify backups were created under backups/editors
        let bak_count = fs::read_dir(root.join("backups").join("editors"))
            .unwrap()
            .count();
        assert!(bak_count >= 7);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn extracts_models_from_basalt_config() {
        let val = json!({
            "version": 2,
            "engine": { "kv": "nvfp4", "reasoning-effort": "high", "vision": "dynamic" },
            "models": [
                {
                    "alias": "Qwen4-35B-A3B",
                    "model": "models/Qwen4-35B-A3B-NVFP4.basalt",
                    "max-context": 1048576
                },
                {
                    "model": "models/Gemma4-26B.basalt",
                    "max-context": 262144,
                    "vision": "off"
                }
            ]
        });
        let models = extract_basalt_models(Some(&val), None);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "Qwen4-35B-A3B");
        assert_eq!(models[0].max_context, 1_048_576);
        assert!(models[0].supports_vision);
        assert_eq!(models[0].kv, "nvfp4");
        assert_eq!(models[1].id, "Gemma4-26B");
        assert!(!models[1].supports_vision);

        // Optional read-only integration test when BASALT_TEST_ROOT is explicitly provided
        if let Ok(root_str) = std::env::var("BASALT_TEST_ROOT") {
            let root = PathBuf::from(root_str);
            if let Ok(raw) = fs::read_to_string(root.join("basalt_config.json")) {
                let live_val: Value = serde_json::from_str(&raw).unwrap();
                let live_models = extract_basalt_models(Some(&live_val), None);
                assert!(!live_models.is_empty());
                let detected = detect_editors(&root, "http://127.0.0.1:8080", &live_models);
                for ed in detected.iter().filter(|e| e.detected) {
                    println!(
                        "DETECTED: {} | status={:?} | details={} | warn={:?}",
                        ed.kind.display_name(),
                        ed.status,
                        ed.detection_details,
                        ed.warning
                    );
                }
            }
        }
    }
}
