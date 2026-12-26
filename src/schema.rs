use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingScope {
    Server,
    Engine,
    ModelOrEngine,
    ModelOnly,
}

impl SettingScope {
    pub fn applies_to_server(self) -> bool {
        matches!(self, SettingScope::Server)
    }

    pub fn applies_to_shared_engine(self) -> bool {
        matches!(self, SettingScope::Engine | SettingScope::ModelOrEngine)
    }

    pub fn applies_to_model(self) -> bool {
        matches!(self, SettingScope::ModelOnly | SettingScope::ModelOrEngine | SettingScope::Engine)
    }

    pub fn badge(self) -> &'static str {
        match self {
            SettingScope::Server => "server",
            SettingScope::Engine => "engine",
            SettingScope::ModelOrEngine => "model / engine",
            SettingScope::ModelOnly => "model",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingKind {
    Bool,
    Int,
    Float,
    Enum,
    String,
    Path,
    Dir,
    StringList,
    Pair,
}

#[derive(Debug, Clone)]
pub struct SettingSpec {
    pub key: String,
    pub scope: SettingScope,
    pub kind: SettingKind,
    pub choices: Vec<String>,
    pub default_hint: String,
    pub category: String,
    pub help: String,
    pub advanced: bool,
    /// Architectures that take the flag (`data/flags.toml` `models`); empty means every model.
    pub models: Vec<String>,
    /// Architectures that refuse the flag (`data/flags.toml` `except`).
    pub except: Vec<String>,
    /// Longer description from the flag table's `doc` row, shown in tooltips.
    pub doc: String,
}

impl SettingSpec {
    pub fn new(key: impl Into<String>, scope: SettingScope, kind: SettingKind, category: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            scope,
            kind,
            choices: Vec::new(),
            default_hint: String::new(),
            category: category.into(),
            help: String::new(),
            advanced: false,
            models: Vec::new(),
            except: Vec::new(),
            doc: String::new(),
        }
    }

    pub fn applies_to_arch(&self, arch: &str) -> bool {
        !self.except.iter().any(|a| a == arch) && (self.models.is_empty() || self.models.iter().any(|a| a == arch))
    }

    /// "only qwen4exp, museglimmer" / "not glm5next" / "" for flags every model takes.
    pub fn models_note(&self) -> String {
        if !self.models.is_empty() {
            format!("only {}", self.models.join(", "))
        } else if !self.except.is_empty() {
            format!("not {}", self.except.join(", "))
        } else {
            String::new()
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct DiscoveredSchema {
    pub loading: bool,
    pub error: Option<String>,
    pub engine_flag_count: usize,
    pub server_option_count: usize,
    pub settings: Vec<SettingSpec>,
    pub categories: Vec<String>,
    /// Every flag the installed `basalt --list-flags` prints.
    pub engine_flags: HashSet<String>,
    /// Keys the server reads itself (`[server]` in `data/flags.toml`); it may translate their values.
    pub server_keys: HashSet<String>,
    /// Whether `data/flags.toml` was read, so per-model filtering is trustworthy.
    pub has_flag_table: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FlagTableEntry {
    pub models: Vec<String>,
    pub except: Vec<String>,
    pub switch: bool,
    pub kind: String,
    pub choices: Vec<String>,
    pub default: String,
    pub help: String,
    pub doc_text: String,
    pub doc_default: String,
}

fn toml_scalar(v: &toml::Value) -> String {
    match v {
        toml::Value::String(s) => s.clone(),
        toml::Value::Integer(i) => i.to_string(),
        toml::Value::Float(f) => f.to_string(),
        toml::Value::Boolean(b) => b.to_string(),
        _ => String::new(),
    }
}

fn toml_strings(v: Option<&toml::Value>) -> Vec<String> {
    v.and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default()
}

fn clean_table_text(s: &str) -> String {
    s.replace('`', "").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Reads the `[engine]` and `[server]` sections of Basalt's `data/flags.toml`.
/// Returns the merged entries and the set of keys the server section declares.
pub fn parse_flag_table(src: &str) -> Result<(HashMap<String, FlagTableEntry>, HashSet<String>), String> {
    let root: toml::Table = src.parse().map_err(|e| format!("data/flags.toml: {e}"))?;
    let mut out: HashMap<String, FlagTableEntry> = HashMap::new();
    let mut server_keys = HashSet::new();
    for section in ["engine", "server"] {
        let Some(tbl) = root.get(section).and_then(|v| v.as_table()) else { continue };
        for (name, item) in tbl {
            let Some(item) = item.as_table() else { continue };
            if name.starts_with('-') {
                continue;
            }
            if section == "server" {
                server_keys.insert(name.clone());
            }
            let flag = item.get("flag").and_then(|v| v.as_table());
            let doc = item.get("doc").and_then(|v| v.as_table());
            let e = out.entry(name.clone()).or_default();
            let is_new = e.kind.is_empty() && !e.switch && e.help.is_empty();
            if let Some(f) = flag {
                if e.models.is_empty() {
                    e.models = toml_strings(f.get("models"));
                }
                if e.except.is_empty() {
                    e.except = toml_strings(f.get("except"));
                }
                if is_new {
                    e.switch = if section == "engine" {
                        f.get("value").is_none()
                    } else {
                        matches!(f.get("action").and_then(|a| a.as_str()), Some("switch" | "on-off"))
                    };
                    e.kind = f.get("type").map(toml_scalar).unwrap_or_default();
                    e.choices = toml_strings(f.get("choices"));
                }
                if e.default.is_empty() {
                    e.default = f.get("default").map(toml_scalar).unwrap_or_default();
                }
            }
            if e.help.is_empty() {
                let raw = match item.get("help") {
                    Some(toml::Value::String(s)) => s.clone(),
                    Some(toml::Value::Array(a)) => a
                        .iter()
                        .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
                        .collect::<Vec<_>>()
                        .join(" "),
                    _ => String::new(),
                };
                let mut h = clean_table_text(&raw);
                if let Some(f) = flag {
                    for k in ["default", "min", "max"] {
                        if let Some(v) = f.get(k) {
                            h = h.replace(&format!("{{{k}}}"), &toml_scalar(v));
                        }
                    }
                }
                e.help = h;
            }
            if let Some(d) = doc {
                if e.doc_text.is_empty() {
                    e.doc_text = d.get("text").and_then(|v| v.as_str()).map(clean_table_text).unwrap_or_default();
                }
                if e.doc_default.is_empty() {
                    e.doc_default = d.get("default").and_then(|v| v.as_str()).map(clean_table_text).unwrap_or_default();
                }
            }
        }
    }
    Ok((out, server_keys))
}

/// Fills model applicability, types, defaults and help from the flag table. The installed binary's
/// `--list-flags` still decides which flags exist, so table rows for newer engines stay hidden.
fn apply_flag_table(by_key: &mut BTreeMap<String, SettingSpec>, table: &HashMap<String, FlagTableEntry>) {
    for (k, spec) in by_key.iter_mut() {
        let Some(t) = table.get(k) else { continue };
        spec.models = t.models.clone();
        spec.except = t.except.clone();
        if spec.scope == SettingScope::Engine {
            if t.switch {
                spec.kind = SettingKind::Bool;
            } else if t.kind == "choice" && !t.choices.is_empty() {
                spec.kind = SettingKind::Enum;
                spec.choices = t.choices.iter().filter(|c| !c.is_empty()).cloned().collect();
            } else if spec.kind == SettingKind::String {
                match t.kind.as_str() {
                    "int" | "i64" | "count" => spec.kind = SettingKind::Int,
                    "f64" => spec.kind = SettingKind::Float,
                    _ => {}
                }
            }
        }
        if spec.default_hint.is_empty() {
            spec.default_hint = if t.doc_default.is_empty() { t.default.clone() } else { t.doc_default.clone() };
        }
        if spec.help.is_empty() {
            spec.help = if t.help.is_empty() { t.doc_text.clone() } else { t.help.clone() };
        }
        if !t.doc_text.is_empty() && t.doc_text != spec.help {
            spec.doc = t.doc_text.clone();
        }
    }
}

pub struct SchemaManager {
    pub state: Arc<Mutex<DiscoveredSchema>>,
}

impl Default for SchemaManager {
    fn default() -> Self {
        Self {
            state: Arc::new(Mutex::new(DiscoveredSchema::default())),
        }
    }
}

impl SchemaManager {
    pub fn refresh(&self, root: PathBuf) {
        {
            let mut st = self.state.lock().unwrap();
            st.loading = true;
            st.error = None;
        }
        let state = self.state.clone();
        thread::spawn(move || {
            let discovered = discover_schema(&root);
            *state.lock().unwrap() = discovered;
        });
    }
}

/// CLI-only / one-shot benchmark / diagnostic flags from `basalt.exe` that never belong in `basalt_config.json`.
pub(crate) fn is_cli_only_engine_flag(key: &str) -> bool {
    matches!(
        key,
        "model"
            | "alias"
            | "config"
            | "help"
            | "version"
            | "list-flags"
            | "serve"
            | "tokens"
            | "tokens-file"
            | "max-new"
            | "greedy"
            | "gpu-plan"
            | "gpu"
            | "gpu-mode"
            | "gpu-share"
            | "vision"
            | "vision-external"
            | "vision-exe"
            | "stop-eos"
            | "eos-ids"
            | "grammar"
            | "more-samplers"
            | "kv-pool"
            | "max-running"
            | "temperature"
            | "top-p"
            | "top-k"
            | "min-p"
            | "seed"
            | "image"
            | "image-at"
            | "image-pad-id"
            | "ppl-base"
            | "ppl-out"
            | "dump-residual"
            | "dump-routing"
            | "dump-mixed"
            | "dump-final-r"
            | "stage-timing"
            | "graph-only"
            | "gpu-only-full"
            | "gpu-stages"
            | "stats"
            | "no-pool"
            | "force-zero-doorbell"
            | "ple-delay-us"
            | "prefill-until"
            | "spec-corrupt"
            | "spec-oracle"
    )
}

fn is_advanced_flag(key: &str) -> bool {
    key.starts_with("diag-")
        || key.starts_with("trace-")
        || key.starts_with("yarn-")
        || key.starts_with("rope-")
        || matches!(
            key,
            "exp"
                | "no-capture"
                | "profile"
                | "wait-stats"
                | "gap-warnings"
                | "decode-timing"
                | "draft-log"
                | "reproducible"
                | "turn-token"
                | "tail-role-token"
                | "mock-engine"
                | "script"
                | "tokenizer"
                | "tfs"
                | "typical"
                | "top-a"
                | "xtc-threshold"
                | "xtc-probability"
                | "dynatemp-min"
                | "dynatemp-max"
                | "dynatemp-exponent"
                | "smoothing-factor"
                | "smoothing-curve"
                | "shared-expert-arena"
                | "mmap-experts"
                | "resident-cpu-experts"
        )
}

fn infer_category(key: &str, scope: SettingScope) -> String {
    if key.starts_with("kv") || key.contains("context") || key.starts_with("rope-") || key.starts_with("yarn-") {
        "Context & KV cache".into()
    } else if key.contains("expert")
        || key.contains("vram")
        || key.contains("ram-reserve")
        || key.contains("resident")
        || key.contains("ple-")
        || key.starts_with("adapt-")
        || key.starts_with("peer-")
        || key.starts_with("pool-")
    {
        "Expert cache & memory".into()
    } else if key.contains("conversation-cache") || key.contains("prompt-cache") || key.contains("checkpoint") || key.contains("token") {
        "Conversation cache".into()
    } else if key.contains("draft") || key.starts_with("mtp") || key == "spec" || key == "relaxed-drafting" || key.starts_with("route-") || key == "suffix-draft" {
        "Drafting & routing".into()
    } else if key.starts_with("prefill") || key == "short-read" || key == "no-prompt-skip" {
        "Prompt processing".into()
    } else if key.starts_with("vision") || key.starts_with("image-") || key.starts_with("video-") || key == "media-cache" {
        "Vision & media".into()
    } else if key.starts_with("control-vector") || key.starts_with("cvec-") {
        "Control vectors".into()
    } else if key.starts_with("gpu") || key == "model" || key == "alias" || key == "max-running" {
        "Model & GPUs".into()
    } else if key.starts_with("diag-") || key.starts_with("trace-") || matches!(key, "exp" | "profile" | "wait-stats" | "gap-warnings" | "decode-timing" | "reproducible" | "no-capture") {
        "Diagnostics".into()
    } else if matches!(
        key,
        "temperature"
            | "top-p"
            | "top-k"
            | "min-p"
            | "presence-penalty"
            | "frequency-penalty"
            | "repetition-penalty"
            | "penalty-last-n"
            | "seed"
            | "reasoning-effort"
            | "reasoning-budget-tokens"
            | "thinking-loop-tokens"
            | "thinking-max-codeblocks"
            | "answer-room"
            | "grammar"
            | "gbnf-grammar"
            | "more-samplers"
            | "script-filter"
            | "force-call-on-reopen"
            | "tfs"
            | "typical"
            | "top-a"
            | "xtc-threshold"
            | "xtc-probability"
            | "dynatemp-min"
            | "dynatemp-max"
            | "dynatemp-exponent"
            | "smoothing-factor"
            | "smoothing-curve"
    ) {
        "Sampling & thinking".into()
    } else if scope == SettingScope::Server {
        "Server".into()
    } else {
        "Engine (Other)".into()
    }
}

#[derive(Debug, Deserialize)]
struct PyProbeOutput {
    options: Vec<PyOptionRaw>,
    #[serde(default)]
    engine_value_forms: HashMap<String, Vec<String>>,
}

#[derive(Debug, Deserialize)]
struct PyOptionRaw {
    key: String,
    scope: String,
    kind: String,
    #[serde(default)]
    choices: Vec<String>,
    #[serde(default)]
    default_hint: String,
    #[serde(default)]
    help: String,
}

const PY_SCHEMA_PROBE: &str = r#"
import argparse, json, sys
from pathlib import Path

root = Path(sys.argv[1])
sys.path.insert(0, str(root))
from serve import config as cfg

ap = cfg.build_parser()
opts = cfg.server_options(ap)
entry_set = set(getattr(cfg, "ENTRY_OPTIONS", ()))
model_set = set(getattr(cfg, "MODEL_OPTIONS", ()))
path_set = set(getattr(cfg, "CONFIG_PATHS", ()))
sampling_map = getattr(cfg, "SAMPLING_KEYS", {})
vision_modes = list(getattr(cfg, "VISION_MODES", ("off", "dynamic", "cpu")))
value_forms = dict(getattr(cfg, "ENGINE_VALUE_FORMS", {}))

cli_only = {"engine-bin", "api-key", "api-key-file", "totals-reset", "mock-engine", "script"}
out = []
seen = set()
for name, act in sorted(opts.items()):
    if name in cli_only or name in seen:
        continue
    seen.add(name)
    if name in entry_set:
        scope = "model_only"
    elif name in model_set:
        scope = "model_or_engine"
    else:
        scope = "server"

    choices = [str(c) for c in act.choices] if act.choices else []
    py_key = name.replace("-", "_")
    if name == "vision":
        kind = "enum"
        choices = sorted(set(vision_modes + ["0"]))
    elif act.nargs == 0:
        kind = "bool"
    elif isinstance(act, argparse._AppendAction):
        kind = "string_list"
    elif choices:
        kind = "enum"
    elif name in path_set or name.endswith("-dir") or name.endswith("-exe") or name.endswith("-file"):
        kind = "dir" if name.endswith("-dir") or name == "tokenizer" else "path"
    elif py_key in sampling_map:
        conv = sampling_map[py_key][0]
        kind = "int" if conv is int else "float"
    else:
        t = act.type
        tname = getattr(t, "__name__", "")
        ret = getattr(t, "__annotations__", {}).get("return") if callable(t) else None
        if t is int or tname in ("int", "running_count", "budget_count") or ret in (int, "int"):
            kind = "int"
        elif t is float or tname in ("float", "cost_rate") or ret in (float, "float"):
            kind = "float"
        else:
            kind = "string"

    def_val = act.default
    if def_val is None or def_val is argparse.SUPPRESS:
        def_str = ""
    elif isinstance(def_val, (bool, int, float, str)):
        def_str = str(def_val)
    else:
        def_str = ""

    help_txt = " ".join((act.help or "").split())
    out.append({
        "key": name,
        "scope": scope,
        "kind": kind,
        "choices": choices,
        "default_hint": def_str,
        "help": help_txt,
    })

print(json.dumps({"options": out, "engine_value_forms": value_forms}))
"#;

fn find_python_bin(root: &Path) -> Option<PathBuf> {
    let venv_win = root.join(".venv").join("Scripts").join("python.exe");
    if venv_win.exists() {
        return Some(venv_win);
    }
    let venv_nix = root.join(".venv").join("bin").join("python");
    if venv_nix.exists() {
        return Some(venv_nix);
    }
    Some(PathBuf::from("python"))
}

fn run_capture_combined(dir: &Path, program: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(program);
    cmd.current_dir(dir).args(args);
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().ok()?;
    let so = String::from_utf8_lossy(&out.stdout);
    let se = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() && so.trim().is_empty() && se.trim().is_empty() {
        return None;
    }
    let mut combined = String::with_capacity(so.len() + se.len() + 1);
    if !so.is_empty() {
        combined.push_str(&so);
    }
    if !se.is_empty() {
        if !combined.is_empty() {
            combined.push('\n');
        }
        combined.push_str(&se);
    }
    Some(combined)
}

fn run_python_config_probe(root: &Path) -> Result<PyProbeOutput, String> {
    let py = find_python_bin(root).ok_or_else(|| "Python interpreter not found".to_string())?;
    let root_str = root.to_string_lossy().to_string();
    let mut cmd = Command::new(&py);
    cmd.current_dir(root).args(["-c", PY_SCHEMA_PROBE, &root_str]);
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().map_err(|e| format!("Cannot run Python probe: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("serve.config probe failed: {err}"));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    serde_json::from_str::<PyProbeOutput>(&stdout).map_err(|e| format!("Invalid probe JSON: {e}"))
}

#[derive(Debug, Clone, Default)]
pub struct DocMeta {
    pub category: String,
    pub default_hint: String,
    pub description: String,
}

/// Parses `docs/configuration/index.md` tables to enrich categories, defaults, and descriptions.
pub fn parse_docs_configuration(md: &str) -> HashMap<String, DocMeta> {
    let mut out = HashMap::new();
    let mut current_cat = String::new();

    for line in md.lines() {
        let t = line.trim();
        if let Some(h) = t.strip_prefix("## ") {
            current_cat = h.trim().to_string();
            continue;
        }
        if !t.starts_with('|') || t.starts_with("| ---") || t.starts_with("| Setting") {
            continue;
        }
        let cols: Vec<&str> = t.trim_matches('|').split('|').map(|c| c.trim()).collect();
        if cols.len() < 5 {
            continue;
        }
        let setting_col = cols[0];
        let default_col = cols[3].replace('`', "");
        let desc_col = cols[4].replace('`', "");

        // Extract every backticked key name in the first column (e.g. `temperature`, `top-p`)
        let mut keys = Vec::new();
        let mut rest = setting_col;
        while let Some(s) = rest.find('`') {
            rest = &rest[s + 1..];
            if let Some(e) = rest.find('`') {
                let raw_k = rest[..e].trim();
                // Ignore bracket hints like `[P]` or `--no-grammar`
                if let Some(clean) = raw_k.split_whitespace().next() {
                    let norm = clean.trim_start_matches("--").to_ascii_lowercase();
                    if !norm.is_empty()
                        && !norm.starts_with('[')
                        && norm.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                    {
                        keys.push(norm);
                    }
                }
                rest = &rest[e + 1..];
            } else {
                break;
            }
        }

        for k in keys {
            out.entry(k).or_insert_with(|| DocMeta {
                category: current_cat.clone(),
                default_hint: default_col.clone(),
                description: desc_col.clone(),
            });
        }
    }
    out
}

#[derive(Debug, Clone)]
struct ParsedHelpFlag {
    arg_token: Option<String>,
    choices: Vec<String>,
    help: String,
}

fn infer_engine_kind(key: &str, arg_token: Option<&str>, choices: &[String], value_forms: &HashMap<String, Vec<String>>) -> SettingKind {
    if value_forms.contains_key(key) {
        return SettingKind::Pair;
    }
    if !choices.is_empty() {
        return SettingKind::Enum;
    }
    if key == "control-vector" || key == "control-vector-scaled" {
        return SettingKind::Path;
    }
    if key == "cvec-dir" {
        return SettingKind::String;
    }
    let Some(tok) = arg_token else {
        return SettingKind::Bool;
    };
    let clean = tok.trim_matches(|c| c == '[' || c == ']');
    let upper = clean.to_ascii_uppercase();
    if upper == "DIR" || (key.ends_with("-dir") && key != "cvec-dir") {
        SettingKind::Dir
    } else if upper == "FILE" || upper == "PATH" || upper == "P" || key.contains("profile") || key.contains("vector") || key.ends_with("-log") {
        SettingKind::Path
    } else if matches!(upper.as_str(), "N" | "M" | "U" | "S" | "MS" | "SECONDS" | "R" | "N|AUTO")
        || key.ends_with("-mib")
        || key.ends_with("-gib")
        || key.ends_with("-tokens")
        || key.ends_with("-seconds")
        || key.ends_with("-ms")
        || key.ends_with("-workers")
        || key.ends_with("-swaps")
        || key.ends_with("-every")
        || key.ends_with("-slots")
        || key.ends_with("-window")
        || key.ends_with("-context")
        || key == "spec"
        || key == "ple-row-cache"
        || key == "ple-inflight"
        || key == "short-read"
        || key == "suffix-draft"
        || key == "prompt-cache"
    {
        if clean.contains('|') {
            SettingKind::String
        } else {
            SettingKind::Int
        }
    } else if matches!(upper.as_str(), "F" | "P" | "LAMBDA")
        || key.ends_with("-decay")
        || key.ends_with("-share")
        || key.ends_with("-scale")
        || key.ends_with("-factor")
        || key.starts_with("yarn-")
        || key == "relaxed-drafting"
        || key == "route-prior"
    {
        SettingKind::Float
    } else {
        SettingKind::String
    }
}

/// Parses `basalt.exe --help` and merges it with the authoritative `--list-flags` set.
pub fn parse_engine_flags(
    list_flags_stdout: &str,
    help_stdout: &str,
    value_forms: &HashMap<String, Vec<String>>,
) -> (usize, Vec<SettingSpec>) {
    let mut all_flags: HashSet<String> = HashSet::new();
    for tok in list_flags_stdout.split_whitespace() {
        if let Some(k) = tok.strip_prefix("--") {
            let k = k.trim();
            if !k.is_empty() {
                all_flags.insert(k.to_string());
            }
        }
    }
    let total_flags = all_flags.len();

    let mut help_map: BTreeMap<String, ParsedHelpFlag> = BTreeMap::new();
    let mut active_key: Option<String> = None;

    for raw_line in help_stdout.lines() {
        // Option header lines start with two spaces followed by `--`
        if raw_line.starts_with("  --") {
            let trimmed = raw_line.trim_start();
            // Split into left signature and right description (separated by >= 2 spaces)
            let (sig, desc) = match trimmed.find("  ") {
                Some(idx) => (&trimmed[..idx], trimmed[idx..].trim()),
                None => (trimmed, ""),
            };
            let parts: Vec<&str> = sig.split_whitespace().collect();
            if let Some(first) = parts.first().and_then(|s| s.strip_prefix("--")) {
                let key = first.to_string();
                let arg_tok = parts.get(1).copied();

                // Extract literal lowercase choices (e.g. `direct|ram`, `fp16|int8`, or repeated `--kv nvfp4`)
                let mut new_choices: Vec<String> = Vec::new();
                if let Some(arg) = arg_tok {
                    let clean = arg.trim_matches(|c| c == '[' || c == ']');
                    if clean.contains('|') {
                        let cands: Vec<String> = clean.split('|').map(|s| s.to_string()).collect();
                        if cands.iter().all(|c| c.chars().all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '-')) {
                            new_choices.extend(cands);
                        }
                    } else if clean.chars().all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
                        && !clean.is_empty()
                    {
                        // Literal choice (e.g. `--kv nvfp4`, `--kv q4_0`, `--kv k8v4`)
                        new_choices.push(clean.to_string());
                    }
                }

                // Also capture multi-flag lines like `--yarn-ext-factor F --yarn-attn-factor F`
                let multi_flag_count = parts.iter().filter(|p| p.starts_with("--")).count();
                if multi_flag_count > 1 {
                    let mut i = 0;
                    while i < parts.len() {
                        if let Some(fk) = parts[i].strip_prefix("--") {
                            let farg = parts.get(i + 1).copied().filter(|p| !p.starts_with("--"));
                            let entry = help_map.entry(fk.to_string()).or_insert_with(|| ParsedHelpFlag {
                                arg_token: farg.map(|s| s.to_string()),
                                choices: Vec::new(),
                                help: desc.to_string(),
                            });
                            if entry.help.is_empty() && !desc.is_empty() {
                                entry.help = desc.to_string();
                            }
                            i += if farg.is_some() { 2 } else { 1 };
                        } else {
                            i += 1;
                        }
                    }
                    active_key = Some(key);
                    continue;
                }

                let entry = help_map.entry(key.clone()).or_insert_with(|| ParsedHelpFlag {
                    arg_token: arg_tok.map(|s| s.to_string()),
                    choices: Vec::new(),
                    help: String::new(),
                });
                if entry.arg_token.is_none() {
                    entry.arg_token = arg_tok.map(|s| s.to_string());
                }
                for c in new_choices {
                    if !entry.choices.contains(&c) {
                        entry.choices.push(c);
                    }
                }
                if !desc.is_empty() {
                    if !entry.help.is_empty() {
                        entry.help.push(' ');
                    }
                    entry.help.push_str(desc);
                }
                active_key = Some(key);
            }
        } else if raw_line.starts_with("                       ") || raw_line.starts_with("                 ") {
            let cont = raw_line.trim();
            if !cont.is_empty() {
                if let Some(k) = &active_key {
                    if let Some(entry) = help_map.get_mut(k) {
                        if !entry.help.is_empty() {
                            entry.help.push(' ');
                        }
                        entry.help.push_str(cont);
                    }
                }
            }
        } else {
            active_key = None;
        }
    }

    // Ensure every flag from --list-flags is represented (even undocumented ones)
    for k in &all_flags {
        help_map.entry(k.clone()).or_insert_with(|| ParsedHelpFlag {
            arg_token: None,
            choices: Vec::new(),
            help: String::new(),
        });
    }

    let mut specs = Vec::new();
    for (key, pf) in help_map {
        if !all_flags.is_empty() && !all_flags.contains(&key) {
            continue;
        }
        if is_cli_only_engine_flag(&key) {
            continue;
        }
        let kind = infer_engine_kind(&key, pf.arg_token.as_deref(), &pf.choices, value_forms);
        let category = infer_category(&key, SettingScope::Engine);
        let mut help = pf.help;
        let mut default_hint = extract_default_from_help(&help);
        if key == "control-vector" && help.is_empty() {
            help = "Control vector GGUF on the residual stream at scale 1.0 (llama.cpp format).".into();
        } else if key == "cvec-dir" && default_hint.is_empty() {
            default_hint = "per-layer".into();
        } else if key == "cvec-mode" && default_hint.is_empty() {
            default_hint = "add".into();
        }
        specs.push(SettingSpec {
            choices: pf.choices,
            default_hint,
            help,
            advanced: is_advanced_flag(&key),
            ..SettingSpec::new(key.clone(), SettingScope::Engine, kind, category)
        });
    }
    (total_flags, specs)
}

fn extract_default_from_help(help: &str) -> String {
    let lower = help.to_ascii_lowercase();
    if let Some(idx) = lower.find("default ") {
        let tail = &help[idx + 8..];
        let val: String = tail
            .chars()
            .take_while(|&c| c != ')' && c != ';' && c != ',' && c != '.')
            .collect();
        return val.trim().to_string();
    }
    if let Some(idx) = lower.find("default:") {
        let tail = &help[idx + 8..];
        let val: String = tail
            .chars()
            .take_while(|&c| c != ')' && c != ';' && c != ',' && c != '.')
            .collect();
        return val.trim().to_string();
    }
    String::new()
}

pub fn discover_schema(root: &Path) -> DiscoveredSchema {
    let mut out = DiscoveredSchema {
        loading: false,
        ..Default::default()
    };

    let mut errors: Vec<String> = Vec::new();
    let mut by_key: BTreeMap<String, SettingSpec> = BTreeMap::new();
    let mut value_forms: HashMap<String, Vec<String>> = HashMap::new();

    // Pass A: Live Python introspection of serve/config.py
    match run_python_config_probe(root) {
        Ok(probe) => {
            value_forms = probe.engine_value_forms;
            out.server_option_count = probe.options.len();
            for opt in probe.options {
                let scope = match opt.scope.as_str() {
                    "model_only" => SettingScope::ModelOnly,
                    "model_or_engine" => SettingScope::ModelOrEngine,
                    _ => SettingScope::Server,
                };
                let kind = match opt.kind.as_str() {
                    "bool" => SettingKind::Bool,
                    "int" => SettingKind::Int,
                    "float" => SettingKind::Float,
                    "enum" => SettingKind::Enum,
                    "path" => SettingKind::Path,
                    "dir" => SettingKind::Dir,
                    "string_list" => SettingKind::StringList,
                    _ => SettingKind::String,
                };
                let category = infer_category(&opt.key, scope);
                let adv = is_advanced_flag(&opt.key);
                by_key.insert(
                    opt.key.clone(),
                    SettingSpec {
                        choices: opt.choices,
                        default_hint: opt.default_hint,
                        help: opt.help,
                        advanced: adv,
                        ..SettingSpec::new(opt.key, scope, kind, category)
                    },
                );
            }
        }
        Err(e) => errors.push(e),
    }

    // Pass B: Compiled basalt.exe --list-flags + --help (note: basalt --help prints to stderr)
    let exe = root.join("bin").join(if cfg!(windows) { "basalt.exe" } else { "basalt" });
    if exe.exists() {
        let list_out = run_capture_combined(root, &exe, &["--list-flags"]).unwrap_or_default();
        let help_out = run_capture_combined(root, &exe, &["--help"]).unwrap_or_default();
        let (total_flags, engine_specs) = parse_engine_flags(&list_out, &help_out, &value_forms);
        out.engine_flag_count = total_flags;
        out.engine_flags = list_out
            .split_whitespace()
            .filter_map(|t| t.strip_prefix("--"))
            .filter(|t| !t.is_empty())
            .map(String::from)
            .collect();
        for spec in engine_specs {
            // Do not overwrite server/model options already discovered from serve/config.py
            by_key.entry(spec.key.clone()).or_insert(spec);
        }
    } else {
        errors.push(format!("Engine binary not found at {}", exe.display()));
    }

    // Pass B2: per-model applicability, types and help from Basalt's flag table
    if let Ok(src) = fs::read_to_string(root.join("data").join("flags.toml")) {
        match parse_flag_table(&src) {
            Ok((table, server_keys)) => {
                apply_flag_table(&mut by_key, &table);
                out.server_keys = server_keys;
                out.has_flag_table = true;
            }
            Err(e) => errors.push(e),
        }
    }

    // Pass C: Enrich categories, defaults & tooltips from docs/configuration/index.md (optional)
    let docs_path = root.join("docs").join("configuration").join("index.md");
    if let Ok(md) = fs::read_to_string(&docs_path) {
        let docs = parse_docs_configuration(&md);
        for (k, spec) in by_key.iter_mut() {
            if let Some(dm) = docs.get(k) {
                if !dm.category.is_empty() && !spec.advanced {
                    spec.category = dm.category.clone();
                }
                if spec.default_hint.is_empty() && !dm.default_hint.is_empty() {
                    spec.default_hint = dm.default_hint.clone();
                }
                if spec.help.is_empty() && !dm.description.is_empty() {
                    spec.help = dm.description.clone();
                }
            }
        }
    }

    let mut cats: Vec<String> = Vec::new();
    let mut settings: Vec<SettingSpec> = by_key.into_values().collect();
    settings.sort_by(|a, b| a.category.cmp(&b.category).then(a.key.cmp(&b.key)));
    for s in &settings {
        if !cats.contains(&s.category) {
            cats.push(s.category.clone());
        }
    }
    cats.sort();

    out.settings = settings;
    out.categories = cats;
    if !errors.is_empty() && out.settings.is_empty() {
        out.error = Some(errors.join(" | "));
    }
    out
}

const PY_VALIDATE_SCRIPT: &str = r#"
import sys
from pathlib import Path

root = Path(sys.argv[1])
tmp_cfg = sys.argv[2]
sys.path.insert(0, str(root))
from serve import config as cfg

ap = cfg.build_parser()
cf = cfg.load_config_file(tmp_cfg, ap)
engine_bin = root / "bin" / ("basalt.exe" if sys.platform == "win32" else "basalt")
known = cfg.engine_flags_of(str(engine_bin)) if engine_bin.exists() else None
for i, m in enumerate(cf.models):
    cfg.check_engine_flags(m.shared_words + m.own_words, known, f"models[{i}]")
print(f"OK: validated {len(cf.models)} model(s) against serve.config + basalt --list-flags")
"#;

/// Validates raw JSON against Basalt's own `serve.config.load_config_file` + `check_engine_flags`.
pub fn validate_config_with_basalt(root: &Path, raw_json: &str) -> Result<String, String> {
    // Always verify JSON syntax first
    serde_json::from_str::<serde_json::Value>(raw_json).map_err(|e| format!("Invalid JSON syntax: {e}"))?;

    let Some(py) = find_python_bin(root) else {
        return Ok("Valid JSON (Python venv not found for deep Basalt validation).".into());
    };
    if !root.join("serve").join("config.py").exists() {
        return Ok("Valid JSON (serve/config.py not found in selected folder).".into());
    }

    let tmp = std::env::temp_dir().join(format!("basalt-ui-validate-{}.json", std::process::id()));
    fs::write(&tmp, raw_json).map_err(|e| format!("Cannot write temp config: {e}"))?;
    let root_str = root.to_string_lossy().to_string();
    let tmp_str = tmp.to_string_lossy().to_string();

    let mut cmd = Command::new(&py);
    cmd.current_dir(root).args(["-c", PY_VALIDATE_SCRIPT, &root_str, &tmp_str]);
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd.output();
    let _ = fs::remove_file(&tmp);

    match output {
        Ok(o) if o.status.success() => Ok(String::from_utf8_lossy(&o.stdout).trim().to_string()),
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr);
            let last = err
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("Basalt config validation failed")
                .trim();
            Err(last.to_string())
        }
        Err(e) => Err(format!("Validation launch error: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flag_table_sets_model_applicability_and_types() {
        let src = r#"
[engine]
spec.flag = { value = "N", type = "int", default = 4, models = ["qwen4exp"] }
spec.help = "draft tokens (default {default})"
vision.flag = { except = ["mistral5"] }
vision.help = [{ text = "load the `vision` tower" }]
kv.flag = { value = "F", type = "choice", choices = ["fp16", "int8"] }
kv.doc = { text = "KV storage", default = "fp16" }

[server]
fit-max-tokens.flag = { action = "on-off" }
"#;
        let (table, server_keys) = parse_flag_table(src).unwrap();
        assert!(server_keys.contains("fit-max-tokens") && !server_keys.contains("spec"));
        assert!(table["fit-max-tokens"].switch);

        let mut by_key = BTreeMap::new();
        for k in ["spec", "vision", "kv"] {
            by_key.insert(k.to_string(), SettingSpec::new(k, SettingScope::Engine, SettingKind::String, "x"));
        }
        apply_flag_table(&mut by_key, &table);

        let spec = &by_key["spec"];
        assert_eq!(spec.kind, SettingKind::Int);
        assert_eq!(spec.help, "draft tokens (default 4)");
        assert!(spec.applies_to_arch("qwen4exp") && !spec.applies_to_arch("mistral5"));
        assert_eq!(spec.models_note(), "only qwen4exp");

        let vision = &by_key["vision"];
        assert_eq!(vision.kind, SettingKind::Bool);
        assert!(vision.applies_to_arch("qwen4exp") && !vision.applies_to_arch("mistral5"));
        assert_eq!(vision.models_note(), "not mistral5");
        assert!(!vision.help.contains('`'));

        let kv = &by_key["kv"];
        assert_eq!(kv.kind, SettingKind::Enum);
        assert_eq!(kv.choices, ["fp16", "int8"]);
        assert_eq!(kv.default_hint, "fp16");
    }

    #[test]
    fn parses_multiline_kv_choices_and_types_from_help() {
        let list_flags = "--kv --ple-io --max-context --resident-experts --prefill-cpu-share --conversation-cache-dir --tokens --diag-dump";
        let help = r#"  --ple-io direct|ram  n-gram table reads. direct (default): 4 KiB SSD
                       reads
  --kv fp16|int8       KV storage; default fp16
  --kv nvfp4           4-bit K/V
  --kv q4_0            rotated 4-bit K/V
  --kv k8v4            hybrid INT8 K + Q4 V
  --max-context N      KV/state capacity (default 8192)
  --resident-experts   keep experts in RAM
  --prefill-cpu-share F  share of streamed prompt experts (default 0.6)
  --conversation-cache-dir DIR  disk tier folder
"#;

        let (total, specs) = parse_engine_flags(list_flags, help, &HashMap::new());
        assert_eq!(total, 8);
        // --tokens is CLI-only and must be excluded
        assert!(specs.iter().all(|s| s.key != "tokens"));

        let kv = specs.iter().find(|s| s.key == "kv").unwrap();
        assert_eq!(kv.kind, SettingKind::Enum);
        assert_eq!(kv.choices, vec!["fp16", "int8", "nvfp4", "q4_0", "k8v4"]);

        let ple = specs.iter().find(|s| s.key == "ple-io").unwrap();
        assert_eq!(ple.kind, SettingKind::Enum);
        assert_eq!(ple.choices, vec!["direct", "ram"]);

        let ctx = specs.iter().find(|s| s.key == "max-context").unwrap();
        assert_eq!(ctx.kind, SettingKind::Int);
        assert_eq!(ctx.default_hint, "8192");

        let res = specs.iter().find(|s| s.key == "resident-experts").unwrap();
        assert_eq!(res.kind, SettingKind::Bool);

        let share = specs.iter().find(|s| s.key == "prefill-cpu-share").unwrap();
        assert_eq!(share.kind, SettingKind::Float);

        let dir = specs.iter().find(|s| s.key == "conversation-cache-dir").unwrap();
        assert_eq!(dir.kind, SettingKind::Dir);

        let diag = specs.iter().find(|s| s.key == "diag-dump").unwrap();
        assert!(diag.advanced);
    }

    #[test]
    fn parses_docs_configuration_markdown_tables() {
        let md = "\
## Context and KV cache\n\
| Setting | Where | Type, values | Default | What it does |\n\
| --- | --- | --- | --- | --- |\n\
| `max-context` | engine | tokens | 8192 | Longest context. |\n\
| `kv` | engine | `fp16`, `int8`, `nvfp4` | `fp16` | KV storage. |\n";
        let docs = parse_docs_configuration(md);
        assert_eq!(docs["max-context"].category, "Context & KV cache".replace("&", "and"));
        assert_eq!(docs["max-context"].default_hint, "8192");
        assert_eq!(docs["kv"].description, "KV storage.");
    }

    #[test]
    fn control_vector_flags_are_first_class_and_typed_correctly() {
        let list_flags = "--control-vector --control-vector-scaled --control-vector-layer-range --cvec-mode --cvec-dir";
        let help = r#"  --control-vector-scaled FILE:SCALE[,...]  a control vector GGUF on the residual stream (llama.cpp's
                       format; --control-vector FILE = scale 1).  --serve: requests switch it (cvec=0|1)
  --control-vector-layer-range A B  the layers it follows (inclusive; default 1 .. the last)
  --cvec-mode add|project  h += s v (default) or h -= s (h.v) v with v unit
  --cvec-dir per-layer|single:L  each layer's own direction (default) or layer L's everywhere (project)
"#;
        let mut vf = HashMap::new();
        vf.insert("control-vector-layer-range".to_string(), vec!["start".into(), "end".into()]);

        let (_total, specs) = parse_engine_flags(list_flags, help, &vf);
        for key in ["control-vector", "control-vector-scaled", "control-vector-layer-range", "cvec-mode", "cvec-dir"] {
            let s = specs.iter().find(|x| x.key == key).unwrap_or_else(|| panic!("missing {key}"));
            assert!(!s.advanced, "{key} should be visible by default");
            assert_eq!(s.category, "Control vectors");
        }
        assert_eq!(specs.iter().find(|x| x.key == "control-vector").unwrap().kind, SettingKind::Path);
        assert_eq!(specs.iter().find(|x| x.key == "control-vector-scaled").unwrap().kind, SettingKind::Path);
        assert_eq!(specs.iter().find(|x| x.key == "control-vector-layer-range").unwrap().kind, SettingKind::Pair);
        let mode = specs.iter().find(|x| x.key == "cvec-mode").unwrap();
        assert_eq!(mode.kind, SettingKind::Enum);
        assert_eq!(mode.choices, vec!["add", "project"]);
        let dir = specs.iter().find(|x| x.key == "cvec-dir").unwrap();
        assert_eq!(dir.kind, SettingKind::String);
        assert_eq!(dir.default_hint, "per-layer");
    }

    #[test]
    fn live_discovery_and_validation_when_basalt_test_root_set() {
        let Ok(root_str) = std::env::var("BASALT_TEST_ROOT") else {
            return;
        };
        let root = PathBuf::from(root_str);
        let engine_bin = if cfg!(windows) { "basalt.exe" } else { "basalt" };
        if !root.join("bin").join(engine_bin).exists() || !root.join("serve").join("config.py").exists() {
            return;
        }
        let disc = discover_schema(&root);
        assert!(disc.error.is_none(), "unexpected error: {:?}", disc.error);
        assert!(disc.engine_flag_count >= 100, "engine_flag_count={}", disc.engine_flag_count);
        assert!(disc.server_option_count >= 40, "server_option_count={}", disc.server_option_count);
        let kv = disc.settings.iter().find(|s| s.key == "kv").expect("kv flag discovered");
        assert_eq!(kv.kind, SettingKind::Enum);
        assert!(kv.choices.contains(&"nvfp4".to_string()));
        assert!(kv.choices.contains(&"int8".to_string()));
        assert!(disc.settings.iter().any(|s| s.key == "conversation-cache-disk-queue-mib"));
        assert!(disc.settings.iter().any(|s| s.key == "reasoning-effort"));

        if let Ok(raw) = fs::read_to_string(root.join("basalt_config.json")) {
            let res = validate_config_with_basalt(&root, &raw);
            assert!(res.is_ok(), "live basalt_config.json failed validation: {:?}", res);
        }
    }
}
