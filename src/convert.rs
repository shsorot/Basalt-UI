use crate::prereqs::find_basalt_python;
use chrono::Local;
use serde_json::Value;
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, AtomicU32, Ordering},
    Arc, Mutex,
};
use std::thread;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConvertMode {
    Checkpoint,
    Gguf,
    Exl3,
    Utility,
}

impl ConvertMode {
    pub fn label(&self) -> &'static str {
        match self {
            ConvertMode::Checkpoint => "SafeTensors Checkpoint",
            ConvertMode::Gguf => "GGUF -> .basalt",
            ConvertMode::Exl3 => "EXL3 -> .basalt",
            ConvertMode::Utility => "Verify / Attach Drafter",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Qwen4Preset {
    Nvfp4FiveStep,
    Nvfp4SingleStep,
    Mxfp8EightBit,
}

impl Qwen4Preset {
    pub fn label(&self) -> &'static str {
        match self {
            Qwen4Preset::Nvfp4FiveStep => "NVFP4 Optimized (5-step --one-copy, official recipe)",
            Qwen4Preset::Nvfp4SingleStep => "NVFP4 Quick (1-step, no intermediate packs)",
            Qwen4Preset::Mxfp8EightBit => "8-bit MXFP8 + Q8_0 (1-step, highest fidelity)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UtilityAction {
    VerifyPack,
    AttachDflash2,
    AttachDspark,
}

impl UtilityAction {
    pub fn label(&self) -> &'static str {
        match self {
            UtilityAction::VerifyPack => "Verify .basalt against source GGUF (--verify)",
            UtilityAction::AttachDflash2 => "Attach DFlash 2 drafter into Qwen4 pack (--drafter --into)",
            UtilityAction::AttachDspark => "Attach DSpark GGUF into DeepSeek pack (--dspark --into)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectedArch {
    Unknown,
    Qwen4MoE,
    Qwen4Dense,
    Qwen35MoE,
    Qwen35Dense,
    Gemma4,
    Inkling2,
    Ernie55,
    DeepSeek41,
    Hy4Flash,
    Other,
}

impl DetectedArch {
    pub fn label(&self) -> &'static str {
        match self {
            DetectedArch::Unknown => "Unknown",
            DetectedArch::Qwen4MoE => "Qwen4 / Flash-Next MoE (qwen4exp)",
            DetectedArch::Qwen4Dense => "Qwen4 Dense (qwen4exp)",
            DetectedArch::Qwen35MoE => "Qwen3.6 / Qwen3.5 MoE (qwen35moe)",
            DetectedArch::Qwen35Dense => "Qwen3.8-27B / Qwen3.5 Dense (qwen35)",
            DetectedArch::Gemma4 => "Gemma 4 (gemma4)",
            DetectedArch::Inkling2 => "Inkling 2 (inkling2)",
            DetectedArch::Ernie55 => "ERNIE-5.5-Flash (ernie55)",
            DetectedArch::DeepSeek41 => "DeepSeek-V4.1 (deepseek41)",
            DetectedArch::Hy4Flash => "Hy4-flash (hy4flash)",
            DetectedArch::Other => "Custom / GGUF",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SourceInspection {
    pub valid: bool,
    pub model_type: String,
    pub arch: Option<DetectedArch>,
    pub precision_hint: String,
    pub shard_count: usize,
    pub total_size_gib: f64,
    pub direct_bf16_ok: bool,
    pub summary: String,
    pub warning: Option<String>,
}

const QWEN4_TEXT_TYPES: &[&str] = &[
    "qwen4_moe",
    "qwen4_moe_text",
    "qwen4_exp",
    "qwen4_exp_text",
    "qwen4",
    "qwen4_text",
];

const QWEN4_DENSE_TYPES: &[&str] = &["qwen4", "qwen4_text"];

/// Inspects a Hugging Face SafeTensors or EXL3 checkpoint directory in pure Rust
/// (reads only `config.json` + the small JSON header of the first `.safetensors` shard).
pub fn inspect_checkpoint_dir(dir: &Path) -> SourceInspection {
    let mut out = SourceInspection::default();
    if !dir.is_dir() {
        out.summary = "Select a SafeTensors / EXL3 model folder containing config.json".into();
        return out;
    }

    let cfg_path = dir.join("config.json");
    let cfg: Option<Value> = fs::read_to_string(&cfg_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok());
    let model_type = cfg
        .as_ref()
        .and_then(|v| {
            v.get("model_type")
                .and_then(|x| x.as_str())
                .or_else(|| {
                    v.get("text_config")
                        .and_then(|t| t.get("model_type"))
                        .and_then(|x| x.as_str())
                })
        })
        .unwrap_or("")
        .to_string();
    out.model_type = model_type.clone();

    let mut shards: Vec<PathBuf> = Vec::new();
    let mut total_bytes: u64 = 0;
    for search_dir in [dir.to_path_buf(), dir.join("tensors")] {
        if let Ok(entries) = fs::read_dir(&search_dir) {
            for e in entries.flatten() {
                let p = e.path();
                if p.extension().and_then(|s| s.to_str()) == Some("safetensors") {
                    total_bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
                    shards.push(p);
                }
            }
        }
    }
    shards.sort();
    out.shard_count = shards.len();
    out.total_size_gib = total_bytes as f64 / (1024.0 * 1024.0 * 1024.0);

    // Peek first safetensors header to detect BF16 vs NVFP4/FP8/EXL3
    let precision = detect_safetensors_precision(&shards, cfg.as_ref());
    out.precision_hint = precision.clone();

    let is_qwen4 = QWEN4_TEXT_TYPES.contains(&model_type.as_str());
    let is_qwen4_dense = QWEN4_DENSE_TYPES.contains(&model_type.as_str());

    let arch = if is_qwen4_dense {
        DetectedArch::Qwen4Dense
    } else if is_qwen4 {
        DetectedArch::Qwen4MoE
    } else if model_type == "qwen3_5_moe" {
        DetectedArch::Qwen35MoE
    } else if model_type == "gemma4" || model_type == "gemma4_unified" {
        DetectedArch::Gemma4
    } else if model_type == "inkling2_loop" {
        DetectedArch::Inkling2
    } else if model_type == "ernie5_5_moe" {
        DetectedArch::Ernie55
    } else if model_type.contains("deepseek") {
        DetectedArch::DeepSeek41
    } else if model_type == "hy_v4_flash" {
        DetectedArch::Hy4Flash
    } else if model_type.contains("qwen3_5") || model_type.contains("qwen35") {
        DetectedArch::Qwen35Dense
    } else if !model_type.is_empty() {
        DetectedArch::Other
    } else {
        DetectedArch::Unknown
    };
    out.arch = Some(arch);

    if cfg.is_none() || shards.is_empty() {
        out.valid = false;
        out.summary = format!(
            "Folder missing {} (shards found: {})",
            if cfg.is_none() { "config.json" } else { ".safetensors shards" },
            shards.len()
        );
        return out;
    }

    out.valid = true;
    let is_bf16 = precision.starts_with("BF16");
    match arch {
        DetectedArch::Qwen4MoE | DetectedArch::Qwen4Dense => {
            out.direct_bf16_ok = true;
            out.summary = format!(
                "{} · {} · {} shard(s) ({:.2} GiB) — ready for direct SafeTensors -> .basalt conversion!",
                arch.label(),
                precision,
                out.shard_count,
                out.total_size_gib
            );
        }
        DetectedArch::Qwen35MoE | DetectedArch::Gemma4 => {
            out.direct_bf16_ok = true;
            out.summary = format!(
                "{} · {} · {} shard(s) ({:.2} GiB) — ready for direct SafeTensors -> .basalt conversion!",
                arch.label(),
                precision,
                out.shard_count,
                out.total_size_gib
            );
        }
        DetectedArch::Qwen35Dense => {
            out.direct_bf16_ok = !is_bf16;
            out.summary = format!(
                "{} · {} · {} shard(s) ({:.2} GiB)",
                arch.label(),
                precision,
                out.shard_count,
                out.total_size_gib
            );
            if is_bf16 {
                out.warning = Some(
                    "Note: convert.py --checkpoint expects pre-quantized NVFP4/FP8 SafeTensors for dense qwen35 (Qwen3.8-27B). For a BF16 checkpoint (e.g. Heretic output), quantize to GGUF or NVFP4 first, then pack via GGUF or Checkpoint mode."
                        .into(),
                );
            }
        }
        DetectedArch::Inkling2 | DetectedArch::Ernie55 => {
            out.direct_bf16_ok = !is_bf16;
            out.summary = format!(
                "{} · {} · {} shard(s) ({:.2} GiB) — ready for --checkpoint conversion.",
                arch.label(),
                precision,
                out.shard_count,
                out.total_size_gib
            );
        }
        DetectedArch::DeepSeek41 => {
            out.direct_bf16_ok = false;
            out.summary = format!(
                "{} · {} · {} shard(s) ({:.2} GiB) — set --sections-from to a DeepSeek base .basalt pack.",
                arch.label(),
                precision,
                out.shard_count,
                out.total_size_gib
            );
        }
        _ => {
            out.direct_bf16_ok = false;
            out.summary = format!(
                "model_type='{}' · {} · {} shard(s) ({:.2} GiB)",
                model_type, precision, out.shard_count, out.total_size_gib
            );
            if precision == "EXL3" {
                out.warning = Some("Detected EXL3 trellis weights — switch to 'EXL3 -> .basalt' mode with --sections-from.".into());
            } else {
                out.warning = Some("Verify this model_type is supported by tools/convert/convert.py (or convert to GGUF first).".into());
            }
        }
    }

    out
}

fn detect_safetensors_precision(shards: &[PathBuf], cfg: Option<&Value>) -> String {
    if let Some(c) = cfg {
        if let Some(qc) = c.get("quantization_config") {
            let txt = qc.to_string().to_ascii_lowercase();
            if txt.contains("exl3") || txt.contains("trellis") {
                return "EXL3".into();
            }
            if txt.contains("nvfp4") || txt.contains("fp4") {
                return "NVFP4".into();
            }
            if txt.contains("mxfp8") {
                return "MXFP8".into();
            }
            if txt.contains("fp8") {
                return "FP8".into();
            }
        }
    }
    let Some(first) = shards.first() else {
        return "Unknown".into();
    };
    let Ok(mut f) = File::open(first) else {
        return "Unknown".into();
    };
    let mut len_buf = [0u8; 8];
    if f.read_exact(&mut len_buf).is_err() {
        return "Unknown".into();
    }
    let hdr_len = u64::from_le_bytes(len_buf) as usize;
    if hdr_len == 0 || hdr_len > 32 * 1024 * 1024 {
        return "Unknown".into();
    }
    let mut hdr = vec![0u8; hdr_len];
    if f.read_exact(&mut hdr).is_err() {
        return "Unknown".into();
    }
    let Ok(val) = serde_json::from_slice::<Value>(&hdr) else {
        return "Unknown".into();
    };
    let Some(obj) = val.as_object() else {
        return "Unknown".into();
    };
    let mut has_trellis = false;
    let mut has_u8_packed = false;
    let mut has_f8 = false;
    let mut has_bf16 = false;
    let mut has_f16 = false;
    for (k, v) in obj {
        if k == "__metadata__" {
            continue;
        }
        if k.ends_with(".trellis") || k.ends_with(".suh") {
            has_trellis = true;
        }
        if let Some(dt) = v.get("dtype").and_then(|x| x.as_str()) {
            match dt {
                "U8" if k.contains("weight") || k.contains("scale") => has_u8_packed = true,
                "F8_E4M3" => has_f8 = true,
                "BF16" => has_bf16 = true,
                "F16" => has_f16 = true,
                _ => {}
            }
        }
    }
    if has_trellis {
        "EXL3".into()
    } else if has_u8_packed && has_f8 {
        "NVFP4 / FP8".into()
    } else if has_u8_packed {
        "NVFP4 (packed U8)".into()
    } else if has_f8 {
        "FP8 (E4M3)".into()
    } else if has_bf16 {
        "BF16".into()
    } else if has_f16 {
        "FP16".into()
    } else {
        "SafeTensors".into()
    }
}

/// Inspects a GGUF file header (magic + version + key-value metadata for `general.architecture`
/// and `general.name`) and discovers sibling split shards (`-00001-of-0000N.gguf`).
pub fn inspect_gguf_file(path: &Path) -> SourceInspection {
    let mut out = SourceInspection::default();
    if !path.is_file() {
        out.summary = "Select a .gguf file (shard 1 of a split GGUF, or a single GGUF)".into();
        return out;
    }

    let mut total_bytes = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let mut shard_count = 1usize;

    // Detect split shards in same directory (e.g., foo-00001-of-00003.gguf)
    if let (Some(parent), Some(fname)) = (path.parent(), path.file_name().and_then(|s| s.to_str())) {
        if let Some(idx) = fname.find("-00001-of-") {
            let prefix = &fname[..idx];
            if let Ok(entries) = fs::read_dir(parent) {
                let mut count = 0usize;
                let mut sum = 0u64;
                for e in entries.flatten() {
                    let n = e.file_name().to_string_lossy().to_string();
                    if n.starts_with(prefix) && n.ends_with(".gguf") {
                        count += 1;
                        sum += e.metadata().map(|m| m.len()).unwrap_or(0);
                    }
                }
                if count > 0 {
                    shard_count = count;
                    total_bytes = sum;
                }
            }
        }
    }

    out.shard_count = shard_count;
    out.total_size_gib = total_bytes as f64 / (1024.0 * 1024.0 * 1024.0);

    match read_gguf_basic_meta(path) {
        Ok((arch_str, name_str)) => {
            out.valid = true;
            out.model_type = arch_str.clone();
            out.precision_hint = "GGUF".into();
            let arch = match arch_str.as_str() {
                "qwen4exp" | "qwen4_moe" | "qwen4" => DetectedArch::Qwen4MoE,
                "qwen35" => DetectedArch::Qwen35Dense,
                "qwen35moe" => DetectedArch::Qwen35MoE,
                "inkling2" | "inkling2_loop" => DetectedArch::Inkling2,
                "hy_v4_flash" => DetectedArch::Hy4Flash,
                "deepseek41" | "deepseek2" => DetectedArch::DeepSeek41,
                "gemma4" => DetectedArch::Gemma4,
                _ => DetectedArch::Other,
            };
            out.arch = Some(arch);
            let name_disp = if name_str.is_empty() {
                path.file_stem().unwrap_or_default().to_string_lossy().to_string()
            } else {
                name_str
            };
            out.summary = format!(
                "GGUF arch='{arch_str}' · {name_disp} · {shard_count} shard(s) ({:.2} GiB)",
                out.total_size_gib
            );
        }
        Err(e) => {
            out.valid = false;
            out.summary = format!("Invalid GGUF header: {e}");
        }
    }
    out
}

fn read_u32_le(r: &mut impl Read) -> Result<u32, String> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(u32::from_le_bytes(b))
}

fn read_u64_le(r: &mut impl Read) -> Result<u64, String> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b).map_err(|e| e.to_string())?;
    Ok(u64::from_le_bytes(b))
}

fn read_gguf_string(r: &mut impl Read) -> Result<String, String> {
    let n = read_u64_le(r)? as usize;
    if n > 4 * 1024 * 1024 {
        return Err("GGUF string too long".into());
    }
    let mut buf = vec![0u8; n];
    r.read_exact(&mut buf).map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&buf).to_string())
}

fn skip_gguf_value(r: &mut impl Read, vtype: u32) -> Result<(), String> {
    match vtype {
        0 | 1 | 7 => {
            let mut b = [0u8; 1];
            r.read_exact(&mut b).map_err(|e| e.to_string())
        }
        2 | 3 => {
            let mut b = [0u8; 2];
            r.read_exact(&mut b).map_err(|e| e.to_string())
        }
        4 | 5 | 6 => {
            let mut b = [0u8; 4];
            r.read_exact(&mut b).map_err(|e| e.to_string())
        }
        10 | 11 | 12 => {
            let mut b = [0u8; 8];
            r.read_exact(&mut b).map_err(|e| e.to_string())
        }
        8 => {
            let _ = read_gguf_string(r)?;
            Ok(())
        }
        9 => {
            let elem_ty = read_u32_le(r)?;
            let count = read_u64_le(r)?;
            if count > 2_000_000 {
                return Err("GGUF array too large to scan".into());
            }
            for _ in 0..count {
                skip_gguf_value(r, elem_ty)?;
            }
            Ok(())
        }
        other => Err(format!("Unknown GGUF value type {other}")),
    }
}

fn read_gguf_basic_meta(path: &Path) -> Result<(String, String), String> {
    let f = File::open(path).map_err(|e| e.to_string())?;
    let mut r = BufReader::new(f);
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic).map_err(|e| e.to_string())?;
    if &magic != b"GGUF" {
        return Err("Missing GGUF magic header".into());
    }
    let _version = read_u32_le(&mut r)?;
    let _tensor_count = read_u64_le(&mut r)?;
    let kv_count = read_u64_le(&mut r)?;

    let mut arch = String::new();
    let mut name = String::new();
    for _ in 0..kv_count.min(256) {
        let key = read_gguf_string(&mut r)?;
        let vtype = read_u32_le(&mut r)?;
        if vtype == 8 && (key == "general.architecture" || key == "general.name") {
            let val = read_gguf_string(&mut r)?;
            if key == "general.architecture" {
                arch = val;
            } else {
                name = val;
            }
            if !arch.is_empty() && !name.is_empty() {
                break;
            }
        } else {
            // Stop scanning if we hit giant tokenizer arrays after already finding arch
            if !arch.is_empty() && vtype == 9 {
                break;
            }
            if skip_gguf_value(&mut r, vtype).is_err() {
                break;
            }
        }
    }
    Ok((arch, name))
}

#[derive(Debug, Clone)]
pub struct ConvertRequest {
    pub mode: ConvertMode,
    pub source_path: String,
    pub out_path: String,
    pub model_name: String,

    // Shared / GGUF / EXL3 / Checkpoint options
    pub sections_from: String,
    pub mmproj_path: String,
    pub no_vision: bool,
    pub compat_bf16: bool,
    pub force: bool,
    pub dry_run: bool,
    pub workers: u32,

    // Checkpoint options
    pub qwen4_preset: Qwen4Preset,
    pub detected_arch: DetectedArch,
    pub drafter_dir: String,
    pub expert_stats: String,
    pub expert_device: String, // "cpu" | "cuda"
    pub ple_q: String,         // "iq4_nl" | "q8_0"
    pub dense_q8_0: bool,
    pub head_mode: String,     // "fp8" | "nvfp4"
    pub mlp_nvfp4: bool,
    pub trunk_mode: String,    // "q8" | "bf16"

    // Hy4-flash / GGUF extra
    pub hf_dir: String,
    pub hy4_nvfp4: bool,
    pub hy4_dense_q6k: bool,

    // EXL3 extra
    pub ngram_from_base: bool,
    pub chat_template: String,

    // Utility mode
    pub utility_action: UtilityAction,
    pub utility_pack: String,
    pub utility_extra: String,
    pub undo_dir: String,
}

impl Default for ConvertRequest {
    fn default() -> Self {
        Self {
            mode: ConvertMode::Checkpoint,
            source_path: String::new(),
            out_path: String::new(),
            model_name: String::new(),
            sections_from: String::new(),
            mmproj_path: String::new(),
            no_vision: false,
            compat_bf16: true,
            force: true,
            dry_run: false,
            workers: 0,
            qwen4_preset: Qwen4Preset::Nvfp4FiveStep,
            detected_arch: DetectedArch::Unknown,
            drafter_dir: String::new(),
            expert_stats: String::new(),
            expert_device: "cpu".into(),
            ple_q: "iq4_nl".into(),
            dense_q8_0: false,
            head_mode: "fp8".into(),
            mlp_nvfp4: false,
            trunk_mode: "q8".into(),
            hf_dir: String::new(),
            hy4_nvfp4: false,
            hy4_dense_q6k: false,
            ngram_from_base: true,
            chat_template: String::new(),
            utility_action: UtilityAction::VerifyPack,
            utility_pack: String::new(),
            utility_extra: String::new(),
            undo_dir: String::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConvertStep {
    pub label: String,
    pub args: Vec<String>,
    pub cleanup_after: Vec<PathBuf>,
}

/// Builds the exact `tools/convert/convert.py` step(s) for a conversion request.
pub fn build_convert_steps(req: &ConvertRequest) -> Result<Vec<ConvertStep>, String> {
    let mut steps = Vec::new();
    let force_flag = req.force;

    match req.mode {
        ConvertMode::Checkpoint => {
            let src = req.source_path.trim();
            let out = req.out_path.trim();
            if src.is_empty() {
                return Err("Select a SafeTensors checkpoint directory.".into());
            }
            if out.is_empty() {
                return Err("Specify an output .basalt file path.".into());
            }
            let is_qwen4 = matches!(req.detected_arch, DetectedArch::Qwen4MoE | DetectedArch::Qwen4Dense);
            let has_sections_from = !req.sections_from.trim().is_empty();

            if is_qwen4 && !has_sections_from && req.qwen4_preset == Qwen4Preset::Nvfp4FiveStep {
                // Official 5-step Qwen4 BF16 -> --one-copy NVFP4 pipeline (docs/model-file/qwen4-35b-a3b.md)
                let out_pb = PathBuf::from(out);
                let parent = out_pb.parent().unwrap_or_else(|| Path::new("."));
                let stem = out_pb.file_stem().and_then(|s| s.to_str()).unwrap_or("qwen4");
                let tmp_base = parent.join(format!(".{stem}.step1-base.basalt"));
                let tmp_i8 = parent.join(format!(".{stem}.step2-i8.basalt"));
                let tmp_head = parent.join(format!(".{stem}.step3-head.basalt"));

                // Step 1: NVFP4 experts + PLE + vision + MTP
                let mut s1 = vec![
                    "--checkpoint".into(),
                    src.into(),
                    "--out".into(),
                    tmp_base.display().to_string(),
                    "--expert-device".into(),
                    req.expert_device.clone(),
                    "--ple-q".into(),
                    req.ple_q.clone(),
                    "--force".into(),
                ];
                if !req.expert_stats.trim().is_empty() {
                    s1.extend(["--expert-stats".into(), req.expert_stats.trim().into()]);
                }
                if !req.model_name.trim().is_empty() {
                    s1.extend(["--name".into(), req.model_name.trim().into()]);
                }
                if req.workers > 0 {
                    s1.extend(["--workers".into(), req.workers.to_string()]);
                }
                steps.push(ConvertStep {
                    label: "Step 1/4: Pack calibrated NVFP4 experts, PLE, vision & MTP".into(),
                    args: s1,
                    cleanup_after: Vec::new(),
                });

                // Step 2: dense projections as int8 rows
                let mut s2 = vec![
                    "--checkpoint".into(),
                    src.into(),
                    "--dense-i8".into(),
                    "only".into(),
                    "--splice".into(),
                    tmp_base.display().to_string(),
                    "--out".into(),
                    tmp_i8.display().to_string(),
                    "--force".into(),
                ];
                if req.workers > 0 {
                    s2.extend(["--workers".into(), req.workers.to_string()]);
                }
                steps.push(ConvertStep {
                    label: "Step 2/4: Splice INT8 dense projections (--dense-i8 only)".into(),
                    args: s2,
                    cleanup_after: vec![tmp_base.clone()],
                });

                // Step 3: head INT8 + hyper-connections FP8 + optional DFlash2 drafter
                let mut s3 = vec![
                    "--checkpoint".into(),
                    src.into(),
                    "--splice".into(),
                    tmp_i8.display().to_string(),
                    "--head-i8".into(),
                    "--hc-fp8".into(),
                    "--out".into(),
                    tmp_head.display().to_string(),
                    "--force".into(),
                ];
                if !req.drafter_dir.trim().is_empty() {
                    s3.extend(["--drafter".into(), req.drafter_dir.trim().into()]);
                }
                if req.workers > 0 {
                    s3.extend(["--workers".into(), req.workers.to_string()]);
                }
                steps.push(ConvertStep {
                    label: "Step 3/4: Splice INT8 head, FP8 hyper-connections & drafter".into(),
                    args: s3,
                    cleanup_after: vec![tmp_i8.clone()],
                });

                // Step 4: --one-copy strip replaced copies into final output
                let mut s4 = vec![
                    "--one-copy".into(),
                    "--splice".into(),
                    tmp_head.display().to_string(),
                    "--out".into(),
                    out.into(),
                ];
                if force_flag {
                    s4.push("--force".into());
                }
                steps.push(ConvertStep {
                    label: "Step 4/4: Finalize --one-copy pack".into(),
                    args: s4,
                    cleanup_after: vec![tmp_head],
                });
            } else {
                let mut args = vec!["--checkpoint".into(), src.into()];
                if has_sections_from {
                    args.extend(["--sections-from".into(), req.sections_from.trim().into()]);
                    if req.dense_q8_0 {
                        args.push("--dense-q8-0".into());
                    }
                } else if is_qwen4 {
                    if req.qwen4_preset == Qwen4Preset::Mxfp8EightBit {
                        args.extend([
                            "--experts-mxfp8".into(),
                            "0-39".into(),
                            "--dense-q8-0".into(),
                            "--ple-q".into(),
                            "q8_0".into(),
                            "--head-i8".into(),
                        ]);
                    } else {
                        args.extend([
                            "--expert-device".into(),
                            req.expert_device.clone(),
                            "--ple-q".into(),
                            req.ple_q.clone(),
                        ]);
                        if !req.expert_stats.trim().is_empty() {
                            args.extend(["--expert-stats".into(), req.expert_stats.trim().into()]);
                        }
                        if req.dense_q8_0 {
                            args.push("--dense-q8-0".into());
                        }
                    }
                    if !req.drafter_dir.trim().is_empty() {
                        args.extend(["--drafter".into(), req.drafter_dir.trim().into()]);
                    }
                } else if req.detected_arch == DetectedArch::Inkling2 {
                    if !req.drafter_dir.trim().is_empty() {
                        args.extend(["--dflash2".into(), req.drafter_dir.trim().into()]);
                    }
                    if req.trunk_mode == "bf16" {
                        args.extend(["--trunk".into(), "bf16".into()]);
                    }
                } else if req.detected_arch == DetectedArch::Gemma4 {
                    if !req.drafter_dir.trim().is_empty() {
                        args.extend(["--drafter".into(), req.drafter_dir.trim().into()]);
                    }
                    if req.mlp_nvfp4 {
                        args.push("--mlp-nvfp4".into());
                    }
                } else if req.detected_arch == DetectedArch::Qwen35Dense {
                    if !req.drafter_dir.trim().is_empty() {
                        args.extend(["--drafter".into(), req.drafter_dir.trim().into()]);
                    }
                    if req.head_mode == "nvfp4" {
                        args.extend(["--head".into(), "nvfp4".into()]);
                    }
                } else if !req.drafter_dir.trim().is_empty() {
                    args.extend(["--drafter".into(), req.drafter_dir.trim().into()]);
                }

                if !req.model_name.trim().is_empty() {
                    args.extend(["--name".into(), req.model_name.trim().into()]);
                }
                if req.workers > 0 {
                    args.extend(["--workers".into(), req.workers.to_string()]);
                }
                args.extend(["--out".into(), out.into()]);
                if force_flag {
                    args.push("--force".into());
                }
                steps.push(ConvertStep {
                    label: "Convert SafeTensors checkpoint -> .basalt".into(),
                    args,
                    cleanup_after: Vec::new(),
                });
            }
        }

        ConvertMode::Gguf => {
            let src = req.source_path.trim();
            let out = req.out_path.trim();
            if src.is_empty() {
                return Err("Select a source .gguf file (shard 1 if split).".into());
            }
            if out.is_empty() {
                return Err("Specify an output .basalt file path.".into());
            }
            let mut args = vec!["--gguf".into(), src.into()];
            if !req.sections_from.trim().is_empty() {
                args.extend(["--sections-from".into(), req.sections_from.trim().into()]);
            } else if req.no_vision {
                args.push("--no-vision".into());
            } else if !req.mmproj_path.trim().is_empty() {
                args.extend(["--mmproj".into(), req.mmproj_path.trim().into()]);
            }
            if !req.hf_dir.trim().is_empty() {
                args.extend(["--hf-dir".into(), req.hf_dir.trim().into()]);
            }
            if req.hy4_nvfp4 {
                args.push("--nvfp4".into());
                if req.hy4_dense_q6k {
                    args.push("--dense-q6k".into());
                }
            }
            if req.compat_bf16 {
                args.push("--compat-bf16".into());
            }
            if !req.model_name.trim().is_empty() {
                args.extend(["--name".into(), req.model_name.trim().into()]);
            }
            if req.workers > 0 {
                args.extend(["--workers".into(), req.workers.to_string()]);
            }
            args.extend(["--out".into(), out.into()]);
            if req.dry_run {
                args.push("--dry-run".into());
            }
            if force_flag {
                args.push("--force".into());
            }
            steps.push(ConvertStep {
                label: "Convert GGUF -> .basalt".into(),
                args,
                cleanup_after: Vec::new(),
            });
        }

        ConvertMode::Exl3 => {
            let src = req.source_path.trim();
            let base = req.sections_from.trim();
            let out = req.out_path.trim();
            if src.is_empty() {
                return Err("Select an EXL3 checkpoint folder.".into());
            }
            if base.is_empty() {
                return Err("EXL3 conversion requires --sections-from (an existing base .basalt pack of the same model).".into());
            }
            if out.is_empty() {
                return Err("Specify an output .basalt file path.".into());
            }
            let mut args = vec![
                "--sections-from".into(),
                base.into(),
                "--exl3".into(),
                src.into(),
            ];
            if req.ngram_from_base {
                args.push("--ngram-from-base".into());
            }
            if req.dense_q8_0 {
                args.push("--dense-q8-0".into());
            }
            if !req.chat_template.trim().is_empty() {
                args.extend(["--chat-template".into(), req.chat_template.trim().into()]);
            }
            if !req.model_name.trim().is_empty() {
                args.extend(["--name".into(), req.model_name.trim().into()]);
            }
            if req.workers > 0 {
                args.extend(["--workers".into(), req.workers.to_string()]);
            }
            args.extend(["--out".into(), out.into()]);
            if force_flag {
                args.push("--force".into());
            }
            steps.push(ConvertStep {
                label: "Convert EXL3 -> .basalt".into(),
                args,
                cleanup_after: Vec::new(),
            });
        }

        ConvertMode::Utility => {
            let pack = req.utility_pack.trim();
            let extra = req.utility_extra.trim();
            if pack.is_empty() {
                return Err("Select a target .basalt pack.".into());
            }
            match req.utility_action {
                UtilityAction::VerifyPack => {
                    if extra.is_empty() {
                        return Err("Select the source .gguf file to verify against.".into());
                    }
                    let mut args = vec!["--verify".into(), pack.into(), "--gguf".into(), extra.into()];
                    if req.workers > 0 {
                        args.extend(["--workers".into(), req.workers.to_string()]);
                    }
                    steps.push(ConvertStep {
                        label: "Verify .basalt integrity against source GGUF".into(),
                        args,
                        cleanup_after: Vec::new(),
                    });
                }
                UtilityAction::AttachDflash2 => {
                    if extra.is_empty() {
                        return Err("Select the DFlash 2 drafter folder.".into());
                    }
                    let undo = if req.undo_dir.trim().is_empty() {
                        format!("{pack}.undo")
                    } else {
                        req.undo_dir.trim().into()
                    };
                    steps.push(ConvertStep {
                        label: "Attach DFlash 2 drafter into .basalt pack".into(),
                        args: vec![
                            "--drafter".into(),
                            extra.into(),
                            "--into".into(),
                            pack.into(),
                            "--undo-dir".into(),
                            undo,
                        ],
                        cleanup_after: Vec::new(),
                    });
                }
                UtilityAction::AttachDspark => {
                    if extra.is_empty() {
                        return Err("Select the DSpark drafter .gguf file.".into());
                    }
                    let undo = if req.undo_dir.trim().is_empty() {
                        format!("{pack}.undo")
                    } else {
                        req.undo_dir.trim().into()
                    };
                    steps.push(ConvertStep {
                        label: "Attach DSpark drafter into .basalt pack".into(),
                        args: vec![
                            "--dspark".into(),
                            extra.into(),
                            "--into".into(),
                            pack.into(),
                            "--undo-dir".into(),
                            undo,
                        ],
                        cleanup_after: Vec::new(),
                    });
                }
            }
        }
    }

    Ok(steps)
}

fn quote_shell_arg(a: &str) -> String {
    if a.is_empty() || a.contains(' ') || a.contains('\t') || a.contains('"') {
        format!("\"{}\"", a.replace('"', "\\\""))
    } else {
        a.to_string()
    }
}

pub fn format_steps_preview(basalt_root: &Path, steps: &[ConvertStep]) -> String {
    let py = find_basalt_python(basalt_root)
        .map(|(p, _)| p.display().to_string())
        .unwrap_or_else(|| "python".into());
    let script = basalt_root
        .join("tools")
        .join("convert")
        .join("convert.py")
        .display()
        .to_string();
    steps
        .iter()
        .map(|s| {
            let mut parts = vec![quote_shell_arg(&py), quote_shell_arg(&script)];
            parts.extend(s.args.iter().map(|a| quote_shell_arg(a)));
            parts.join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub struct ConvertManager {
    pub running: Arc<AtomicBool>,
    pub active_pid: Arc<AtomicU32>,
    pub status: Arc<Mutex<String>>,
    pub logs: Arc<Mutex<VecDeque<String>>>,
    pub finished_output: Arc<Mutex<Option<PathBuf>>>,
}

impl Default for ConvertManager {
    fn default() -> Self {
        Self {
            running: Arc::new(AtomicBool::new(false)),
            active_pid: Arc::new(AtomicU32::new(0)),
            status: Arc::new(Mutex::new("Idle".into())),
            logs: Arc::new(Mutex::new(VecDeque::with_capacity(1500))),
            finished_output: Arc::new(Mutex::new(None)),
        }
    }
}

fn push_conv_log(buf: &Arc<Mutex<VecDeque<String>>>, line: String) {
    if let Ok(mut q) = buf.lock() {
        while q.len() >= 1500 {
            q.pop_front();
        }
        q.push_back(line);
    }
}

fn kill_pid_tree(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(windows)]
    {
        let mut cmd = Command::new("taskkill");
        cmd.args(["/PID", &pid.to_string(), "/T", "/F"]);
        cmd.creation_flags(CREATE_NO_WINDOW);
        let _ = cmd.status();
    }
    #[cfg(not(windows))]
    {
        let _ = Command::new("kill").args(["-TERM", &pid.to_string()]).status();
    }
}

impl ConvertManager {
    pub fn start_conversion(
        &self,
        basalt_root: PathBuf,
        req: ConvertRequest,
        open_visible_console: bool,
    ) -> Result<(), String> {
        let script = basalt_root.join("tools").join("convert").join("convert.py");
        if !script.is_file() {
            return Err(format!("Converter script not found at {}", script.display()));
        }
        let (py, _) = find_basalt_python(&basalt_root)
            .ok_or_else(|| "Python 3.12+ not found. Install Python & setup .venv in Prerequisites first.".to_string())?;
        let steps = build_convert_steps(&req)?;

        if open_visible_console {
            return self.launch_in_visible_console(&basalt_root, &py, &script, &steps);
        }

        if self.running.swap(true, Ordering::SeqCst) {
            return Err("A conversion job is already running.".into());
        }

        let running = self.running.clone();
        let active_pid = self.active_pid.clone();
        let status = self.status.clone();
        let logs = self.logs.clone();
        let finished_output = self.finished_output.clone();
        let expected_out = if req.mode != ConvertMode::Utility && !req.dry_run && !req.out_path.trim().is_empty() {
            Some(PathBuf::from(req.out_path.trim()))
        } else {
            None
        };

        *finished_output.lock().unwrap() = None;
        logs.lock().unwrap().clear();

        thread::spawn(move || {
            let mut all_ok = true;
            for (idx, step) in steps.iter().enumerate() {
                let ts = Local::now().format("%H:%M:%S");
                *status.lock().unwrap() = step.label.clone();
                push_conv_log(&logs, format!("[{ts}] === {} ===", step.label));
                let preview_line = format!(
                    "> {} {} {}",
                    py.display(),
                    script.display(),
                    step.args.join(" ")
                );
                push_conv_log(&logs, preview_line);

                let mut cmd = Command::new(&py);
                cmd.current_dir(&basalt_root)
                    .arg("-u")
                    .arg(&script)
                    .args(&step.args)
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());
                #[cfg(windows)]
                cmd.creation_flags(CREATE_NO_WINDOW);

                match cmd.spawn() {
                    Ok(mut child) => {
                        active_pid.store(child.id(), Ordering::SeqCst);
                        if let Some(out) = child.stdout.take() {
                            let l = logs.clone();
                            thread::spawn(move || {
                                let r = BufReader::new(out);
                                for line in r.lines().map_while(Result::ok) {
                                    push_conv_log(&l, line);
                                }
                            });
                        }
                        if let Some(err) = child.stderr.take() {
                            let l = logs.clone();
                            thread::spawn(move || {
                                let r = BufReader::new(err);
                                for line in r.lines().map_while(Result::ok) {
                                    push_conv_log(&l, line);
                                }
                            });
                        }
                        match child.wait() {
                            Ok(st) if st.success() => {
                                for tmp in &step.cleanup_after {
                                    if tmp.exists() {
                                        let _ = fs::remove_file(tmp);
                                        push_conv_log(
                                            &logs,
                                            format!("[cleanup] removed intermediate {}", tmp.display()),
                                        );
                                    }
                                }
                            }
                            Ok(st) => {
                                let code = st.code().unwrap_or(-1);
                                push_conv_log(
                                    &logs,
                                    format!("=== Step {} FAILED (exit code {code}) ===", idx + 1),
                                );
                                *status.lock().unwrap() = format!("Failed (exit {code})");
                                all_ok = false;
                                break;
                            }
                            Err(e) => {
                                push_conv_log(&logs, format!("=== Wait error: {e} ==="));
                                *status.lock().unwrap() = format!("Error: {e}");
                                all_ok = false;
                                break;
                            }
                        }
                    }
                    Err(e) => {
                        push_conv_log(&logs, format!("=== Launch error: {e} ==="));
                        *status.lock().unwrap() = format!("Launch error: {e}");
                        all_ok = false;
                        break;
                    }
                }
            }

            if all_ok {
                let ts = Local::now().format("%H:%M:%S");
                push_conv_log(&logs, format!("[{ts}] === Conversion completed successfully! ==="));
                *status.lock().unwrap() = "Completed successfully".into();
                if let Some(out_p) = expected_out {
                    if out_p.is_file() {
                        *finished_output.lock().unwrap() = Some(out_p);
                    }
                }
            }
            active_pid.store(0, Ordering::SeqCst);
            running.store(false, Ordering::SeqCst);
        });

        Ok(())
    }

    fn launch_in_visible_console(
        &self,
        basalt_root: &Path,
        py: &Path,
        script: &Path,
        steps: &[ConvertStep],
    ) -> Result<(), String> {
        #[cfg(windows)]
        {
            let mut bat = String::from("@echo off\r\nsetlocal\r\n");
            bat.push_str(&format!("cd /d \"{}\"\r\n", basalt_root.display()));
            for step in steps {
                bat.push_str(&format!("echo === {} ===\r\n", step.label));
                let mut parts = vec![
                    quote_shell_arg(&py.display().to_string()),
                    "-u".into(),
                    quote_shell_arg(&script.display().to_string()),
                ];
                parts.extend(step.args.iter().map(|a| quote_shell_arg(a)));
                bat.push_str(&format!("{}\r\nif errorlevel 1 goto :fail\r\n", parts.join(" ")));
                for tmp in &step.cleanup_after {
                    bat.push_str(&format!("del /f /q \"{}\"\r\n", tmp.display()));
                }
            }
            bat.push_str("echo.\r\necho === Conversion completed successfully! ===\r\npause\r\nexit /b 0\r\n:fail\r\necho.\r\necho === Conversion failed (errorlevel %ERRORLEVEL%) ===\r\npause\r\nexit /b %ERRORLEVEL%\r\n");

            let bat_path = std::env::temp_dir().join("basalt_ui_convert.cmd");
            fs::write(&bat_path, bat).map_err(|e| format!("Cannot write temp script: {e}"))?;
            let mut cmd = Command::new("cmd.exe");
            cmd.args(["/C", "call", &bat_path.display().to_string()]);
            cmd.creation_flags(CREATE_NEW_CONSOLE);
            cmd.spawn()
                .map_err(|e| format!("Failed to open console window: {e}"))?;
            push_conv_log(
                &self.logs,
                format!("Launched conversion in visible console window ({} step(s)).", steps.len()),
            );
            *self.status.lock().unwrap() = "Launched in visible console window".into();
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let preview = format_steps_preview(basalt_root, steps);
            let combined = preview.replace('\n', " && ");
            crate::prereqs::launch_install_in_visible_console(&combined, "Basalt Converter")
        }
    }

    pub fn cancel(&self) {
        let pid = self.active_pid.swap(0, Ordering::SeqCst);
        if pid != 0 {
            kill_pid_tree(pid);
            push_conv_log(&self.logs, "=== Conversion cancelled by user ===".into());
            *self.status.lock().unwrap() = "Cancelled".into();
            self.running.store(false, Ordering::SeqCst);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("basalt_convert_test_{tag}_{nanos}"));
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn write_fake_safetensors(path: &Path, header_json: &str) {
        let hb = header_json.as_bytes();
        let mut bytes = Vec::with_capacity(8 + hb.len() + 16);
        bytes.extend_from_slice(&(hb.len() as u64).to_le_bytes());
        bytes.extend_from_slice(hb);
        bytes.extend_from_slice(&[0u8; 16]);
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn inspects_bf16_qwen4_and_qwen35_safetensors_accurately() {
        // Qwen4 BF16 checkpoint (e.g., Heretic output)
        let q4_dir = temp_dir("q4");
        fs::write(q4_dir.join("config.json"), r#"{"model_type": "qwen4_moe", "hidden_size": 2048}"#).unwrap();
        write_fake_safetensors(
            &q4_dir.join("model-00001-of-00002.safetensors"),
            r#"{"model.layers.0.self_attn.q_proj.weight":{"dtype":"BF16","shape":[2048,2048],"data_offsets":[0,8]}}"#,
        );
        let insp = inspect_checkpoint_dir(&q4_dir);
        assert!(insp.valid);
        assert_eq!(insp.arch, Some(DetectedArch::Qwen4MoE));
        assert_eq!(insp.precision_hint, "BF16");
        assert!(insp.direct_bf16_ok);
        assert!(insp.warning.is_none());

        // Dense Qwen3.5 BF16 checkpoint warns that NVFP4/FP8 or GGUF is expected
        let q35_dir = temp_dir("q35");
        fs::write(q35_dir.join("config.json"), r#"{"model_type": "qwen3_5", "hidden_size": 5120}"#).unwrap();
        write_fake_safetensors(
            &q35_dir.join("model.safetensors"),
            r#"{"model.layers.0.mlp.down_proj.weight":{"dtype":"BF16","shape":[5120,5120],"data_offsets":[0,8]}}"#,
        );
        let insp35 = inspect_checkpoint_dir(&q35_dir);
        assert!(insp35.valid);
        assert_eq!(insp35.arch, Some(DetectedArch::Qwen35Dense));
        assert!(!insp35.direct_bf16_ok);
        assert!(insp35.warning.is_some());

        let _ = fs::remove_dir_all(&q4_dir);
        let _ = fs::remove_dir_all(&q35_dir);
    }

    #[test]
    fn builds_qwen4_five_step_and_gguf_and_exl3_commands() {
        let mut req = ConvertRequest::default();
        req.mode = ConvertMode::Checkpoint;
        req.detected_arch = DetectedArch::Qwen4MoE;
        req.qwen4_preset = Qwen4Preset::Nvfp4FiveStep;
        req.source_path = r"F:\HF\Qwen4-Heretic".into();
        req.out_path = r"F:\Basalt\models\Qwen4-Heretic-NVFP4.basalt".into();
        req.drafter_dir = r"F:\HF\DFlash2".into();

        let steps = build_convert_steps(&req).expect("qwen4 5-step");
        assert_eq!(steps.len(), 4);
        assert!(steps[0].args.contains(&"--ple-q".to_string()));
        assert!(steps[1].args.contains(&"--dense-i8".to_string()));
        assert!(steps[2].args.contains(&"--head-i8".to_string()));
        assert!(steps[2].args.contains(&"--hc-fp8".to_string()));
        assert!(steps[2].args.contains(&"--drafter".to_string()));
        assert!(steps[3].args.contains(&"--one-copy".to_string()));
        assert_eq!(steps[3].cleanup_after.len(), 1);

        // GGUF mode with --sections-from
        let mut g = ConvertRequest::default();
        g.mode = ConvertMode::Gguf;
        g.source_path = r"F:\GGUF\Model-00001-of-00002.gguf".into();
        g.sections_from = r"F:\Basalt\models\Base.basalt".into();
        g.out_path = r"F:\Basalt\models\Model.basalt".into();
        let gsteps = build_convert_steps(&g).expect("gguf steps");
        assert_eq!(gsteps.len(), 1);
        assert!(gsteps[0].args.contains(&"--gguf".to_string()));
        assert!(gsteps[0].args.contains(&"--sections-from".to_string()));
        assert!(gsteps[0].args.contains(&"--compat-bf16".to_string()));

        // EXL3 without --sections-from returns validation error
        let mut e = ConvertRequest::default();
        e.mode = ConvertMode::Exl3;
        e.source_path = r"F:\EXL3\model".into();
        e.out_path = r"F:\Basalt\models\exl3.basalt".into();
        assert!(build_convert_steps(&e).is_err());
    }
}
