mod detect;
mod patch;
mod unsloth;
mod write;

pub use detect::detect_editors;
#[allow(unused_imports)]
pub use patch::{
    jsonc_remove_path, jsonc_upsert_path, parse_jsonc, patch_codex_toml, patch_hermes_yaml,
    remove_codex_basalt_toml, remove_hermes_basalt_yaml, strip_jsonc,
};
pub use unsloth::resolve_unsloth_exports_dir;
pub use write::{
    configure_editor, install_openvsx_extension, install_vscode_extension, reload_opencode,
    remove_basalt_from_editor, reveal_in_explorer,
};

use crate::api::V1Status;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct BasaltModelInfo {
    pub id: String,
    pub model_path: String,
    pub max_context: u64,
    pub max_output: u64,
    pub supports_vision: bool,
    pub supports_tools: bool,
    pub reasoning_effort: Option<String>,
    pub family: String,
    pub kv: String,
    pub loaded: bool,
}

impl BasaltModelInfo {
    pub fn ctx_label(&self) -> String {
        format_ctx_short(self.max_context)
    }

    pub fn display_name(&self) -> String {
        format!("Basalt: {} ({})", self.id, self.ctx_label())
    }
}

pub fn format_ctx_short(tokens: u64) -> String {
    if tokens >= 1_048_576 && tokens % 1_048_576 == 0 {
        format!("{}M ctx", tokens / 1_048_576)
    } else if tokens >= 1_000_000 {
        format!("{:.1}M ctx", tokens as f64 / 1_048_576.0)
    } else if tokens >= 1024 {
        format!("{}K ctx", tokens / 1024)
    } else {
        format!("{tokens} ctx")
    }
}

pub fn infer_model_family(id: &str, model_path: &str) -> String {
    let s = format!("{} {}", id, model_path).to_ascii_lowercase();
    if s.contains("qwen4") {
        "qwen4".into()
    } else if s.contains("qwen3.8") || s.contains("qwen38") {
        "qwen3.8".into()
    } else if s.contains("qwen3.6") || s.contains("qwen36") {
        "qwen3.6".into()
    } else if s.contains("qwen3.5") || s.contains("qwen35") {
        "qwen3.5".into()
    } else if s.contains("qwen") {
        "qwen".into()
    } else if s.contains("inkling") {
        "inkling2".into()
    } else if s.contains("deepseek") {
        "deepseek".into()
    } else if s.contains("gemma4") || s.contains("gemma") {
        "gemma".into()
    } else if s.contains("glm") {
        "glm".into()
    } else if s.contains("ernie") {
        "ernie".into()
    } else if s.contains("llama") {
        "llama".into()
    } else if s.contains("mistral") {
        "mistral".into()
    } else {
        "local".into()
    }
}

/// Extracts the canonical list of Basalt models from `basalt_config.json`,
/// enriched with live `/v1/status` data when the server is online.
pub fn extract_basalt_models(
    config_value: Option<&Value>,
    status: Option<&V1Status>,
) -> Vec<BasaltModelInfo> {
    let mut live_by_id: HashMap<&str, (u64, bool, bool)> = HashMap::new();
    if let Some(st) = status {
        for m in &st.models {
            let has_img = m
                .architecture
                .input_modalities
                .iter()
                .any(|x| x.eq_ignore_ascii_case("image"));
            live_by_id.insert(m.id.as_str(), (m.meta.n_ctx, has_img, m.status.value == "loaded"));
        }
    }

    let mut out = Vec::new();
    if let Some(cfg) = config_value {
        let engine = cfg.get("engine").and_then(|v| v.as_object());
        let eng_ctx = engine
            .and_then(|e| e.get("max-context"))
            .and_then(|v| v.as_u64());
        let eng_kv = engine
            .and_then(|e| e.get("kv"))
            .and_then(|v| v.as_str())
            .unwrap_or("fp16");
        let eng_effort = engine
            .and_then(|e| e.get("reasoning-effort"))
            .and_then(|v| v.as_str())
            .map(String::from);
        let eng_vision = engine.and_then(|e| e.get("vision"));

        if let Some(models) = cfg.get("models").and_then(|v| v.as_array()) {
            for entry in models {
                let Some(obj) = entry.as_object() else {
                    continue;
                };
                let model_path = obj
                    .get("model")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let alias = obj
                    .get("alias")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(String::from);
                let id = alias.unwrap_or_else(|| {
                    Path::new(&model_path)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("basalt-model")
                        .to_string()
                });
                let live = live_by_id.get(id.as_str()).copied();
                let max_context = obj
                    .get("max-context")
                    .and_then(|v| v.as_u64())
                    .or(eng_ctx)
                    .or_else(|| live.map(|l| l.0).filter(|&c| c > 0))
                    .unwrap_or(131_072);
                let max_output = (max_context / 4).clamp(4096, 32_768);

                let vision_val = obj.get("vision").or(eng_vision);
                let supports_vision = match vision_val {
                    Some(Value::Bool(b)) => *b,
                    Some(Value::String(s)) => {
                        let lo = s.to_ascii_lowercase();
                        !matches!(lo.as_str(), "off" | "none" | "false" | "0")
                    }
                    _ => live.map(|l| l.1).unwrap_or(false),
                };

                let reasoning_effort = obj
                    .get("reasoning-effort")
                    .and_then(|v| v.as_str())
                    .map(String::from)
                    .or_else(|| eng_effort.clone());

                let kv = obj
                    .get("kv")
                    .and_then(|v| v.as_str())
                    .unwrap_or(eng_kv)
                    .to_string();

                let family = infer_model_family(&id, &model_path);
                let loaded = live.map(|l| l.2).unwrap_or(false);

                out.push(BasaltModelInfo {
                    id,
                    model_path,
                    max_context,
                    max_output,
                    supports_vision,
                    supports_tools: true,
                    reasoning_effort,
                    family,
                    kv,
                    loaded,
                });
            }
        }
    }

    if out.is_empty() {
        if let Some(st) = status {
            for m in &st.models {
                let max_context = if m.meta.n_ctx > 0 { m.meta.n_ctx } else { 131_072 };
                let has_img = m
                    .architecture
                    .input_modalities
                    .iter()
                    .any(|x| x.eq_ignore_ascii_case("image"));
                out.push(BasaltModelInfo {
                    id: m.id.clone(),
                    model_path: String::new(),
                    max_context,
                    max_output: (max_context / 4).clamp(4096, 32_768),
                    supports_vision: has_img,
                    supports_tools: true,
                    reasoning_effort: Some("high".into()),
                    family: infer_model_family(&m.id, ""),
                    kv: "auto".into(),
                    loaded: m.status.value == "loaded",
                });
            }
        }
    }

    out
}

pub fn normalize_base_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if let Some(stripped) = trimmed.strip_suffix("/v1") {
        stripped.trim_end_matches('/').to_string()
    } else if trimmed.is_empty() {
        "http://127.0.0.1:8080".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn openai_v1_url(base_url: &str) -> String {
    format!("{}/v1", normalize_base_url(base_url))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorKind {
    OpenCode,
    Zed,
    VsCode,
    VsCodium,
    UnslothStudio,
    VsCodeInsiders,
    HermesAgent,
    ContinueExt,
    ClaudeCode,
    CodexCli,
    Cursor,
    Windsurf,
}

impl EditorKind {
    pub const ALL: &'static [EditorKind] = &[
        EditorKind::OpenCode,
        EditorKind::Zed,
        EditorKind::VsCode,
        EditorKind::VsCodium,
        EditorKind::UnslothStudio,
        EditorKind::HermesAgent,
        EditorKind::ContinueExt,
        EditorKind::ClaudeCode,
        EditorKind::CodexCli,
        EditorKind::VsCodeInsiders,
        EditorKind::Cursor,
        EditorKind::Windsurf,
    ];

    pub fn display_name(&self) -> &'static str {
        match self {
            EditorKind::OpenCode => "OpenCode",
            EditorKind::Zed => "Zed",
            EditorKind::VsCode => "VS Code (Copilot Chat)",
            EditorKind::VsCodium => "VSCodium",
            EditorKind::UnslothStudio => "Unsloth Studio / Desktop",
            EditorKind::VsCodeInsiders => "VS Code Insiders",
            EditorKind::HermesAgent => "Hermes Agent",
            EditorKind::ContinueExt => "Continue Extension",
            EditorKind::ClaudeCode => "Claude Code",
            EditorKind::CodexCli => "Codex CLI",
            EditorKind::Cursor => "Cursor",
            EditorKind::Windsurf => "Windsurf",
        }
    }

    pub fn category(&self) -> &'static str {
        match self {
            EditorKind::OpenCode | EditorKind::HermesAgent => "Coding Agent",
            EditorKind::Zed
            | EditorKind::VsCode
            | EditorKind::VsCodium
            | EditorKind::VsCodeInsiders
            | EditorKind::Cursor
            | EditorKind::Windsurf => "IDE / Editor",
            EditorKind::UnslothStudio => "Local AI Studio",
            EditorKind::ContinueExt => "IDE Extension",
            EditorKind::ClaudeCode | EditorKind::CodexCli => "CLI Agent",
        }
    }

    pub fn slug(&self) -> &'static str {
        match self {
            EditorKind::OpenCode => "opencode",
            EditorKind::Zed => "zed",
            EditorKind::VsCode => "vscode",
            EditorKind::VsCodium => "vscodium",
            EditorKind::UnslothStudio => "unsloth-studio",
            EditorKind::VsCodeInsiders => "vscode-insiders",
            EditorKind::HermesAgent => "hermes",
            EditorKind::ContinueExt => "continue",
            EditorKind::ClaudeCode => "claude-code",
            EditorKind::CodexCli => "codex",
            EditorKind::Cursor => "cursor",
            EditorKind::Windsurf => "windsurf",
        }
    }

    pub fn protocol_label(&self) -> &'static str {
        match self {
            EditorKind::OpenCode | EditorKind::HermesAgent | EditorKind::ContinueExt => "OpenAI /v1",
            EditorKind::Zed => "llama.cpp native",
            EditorKind::VsCode
            | EditorKind::VsCodeInsiders
            | EditorKind::Cursor
            | EditorKind::Windsurf => "Basalt Provider Ext",
            EditorKind::VsCodium => "Open VSX Chat (OpenCode / Continue)",
            EditorKind::UnslothStudio => "llama.cpp / OpenAI /v1 (SQLite)",
            EditorKind::ClaudeCode => "Anthropic /v1/messages",
            EditorKind::CodexCli => "OpenAI Responses /v1",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorSyncStatus {
    NotDetected,
    NotConfigured,
    OutOfSync,
    Synced,
}

#[derive(Debug, Clone, Default)]
pub struct VscodiumExtensions {
    pub opencode_chat: Option<String>,
    pub continue_ext: Option<String>,
    pub opencode_cli_path: Option<PathBuf>,
    pub opencode_config_path: Option<PathBuf>,
    pub continue_config_path: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct DetectedEditor {
    pub kind: EditorKind,
    pub detected: bool,
    pub detection_details: String,
    pub config_path: PathBuf,
    pub config_exists: bool,
    pub status: EditorSyncStatus,
    pub configured_url: Option<String>,
    pub configured_default_model: Option<String>,
    pub listed_models: Vec<String>,
    pub dynamic_model_discovery: bool,
    pub missing_models: Vec<String>,
    pub stale_models: Vec<String>,
    pub extension_installed: Option<String>,
    pub vsix_available: Option<PathBuf>,
    pub cli_path: Option<PathBuf>,
    pub web_url: Option<String>,
    pub vscodium_exts: VscodiumExtensions,
    pub note: Option<String>,
    pub warning: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ConfigureOptions {
    pub base_url: String,
    pub models: Vec<BasaltModelInfo>,
    pub default_model: Option<String>,
    pub set_as_default: bool,
    pub api_key: String,
}

