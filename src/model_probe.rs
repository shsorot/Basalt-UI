//! Asks the installed engine about one model pack without loading its weights:
//! `--gpu-plan` reports the architecture, the KV formats it takes and whether the
//! configured context fits; `--gpu-plan --flag V --help` exits 2 when the pack's
//! parser refuses a flag or value. Runs one job at a time on a background thread.

use crate::schema::{is_cli_only_engine_flag, DiscoveredSchema};
use serde_json::{Map, Value};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// (flag, value, own): `own` is false for a value inherited from the shared `[engine]` section,
/// which the server passes only to models that take the flag.
pub type EngineArg = (String, Option<String>, bool);

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PackReport {
    pub arch: String,
    pub kv_supported: Vec<String>,
    pub kv_default: String,
    pub kv_experimental: Vec<String>,
    /// `memory.verdict` from the planner: "no" means it will not start.
    pub verdict: String,
    pub why: String,
    pub warning: String,
    /// The pack could not be planned at all (bad path, engine missing, crash).
    pub error: String,
    /// The entry's own flags (and their reason) the engine refuses for this pack. Refused shared
    /// flags are not listed: the server leaves them out for this model.
    pub rejected: BTreeMap<String, String>,
}

struct Job {
    ctx: eframe::egui::Context,
    root: PathBuf,
    pack: String,
    pack_abs: PathBuf,
    sig: u64,
    args: Vec<EngineArg>,
}

#[derive(Default)]
struct ProbeState {
    reports: HashMap<PathBuf, (u64, PackReport)>,
    in_flight: Option<(PathBuf, u64)>,
    wanted: Option<Job>,
    running: bool,
    flag_cache: HashMap<(u64, String), Result<(), String>>,
}

#[derive(Default)]
pub struct ProbeManager {
    state: Arc<Mutex<ProbeState>>,
}

fn mtime(p: &Path) -> u128 {
    p.metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

fn engine_exe(root: &Path) -> PathBuf {
    root.join("bin").join(if cfg!(windows) { "basalt.exe" } else { "basalt" })
}

impl ProbeManager {
    /// Returns the newest report for `pack` (possibly for older args) and whether a check is pending.
    pub fn request(
        &self,
        ctx: &eframe::egui::Context,
        root: &Path,
        pack: &str,
        args: &[EngineArg],
    ) -> (Option<PackReport>, bool) {
        let pack_abs = root.join(pack);
        let mut h = DefaultHasher::new();
        args.hash(&mut h);
        mtime(&pack_abs).hash(&mut h);
        mtime(&engine_exe(root)).hash(&mut h);
        let sig = h.finish();

        let mut st = self.state.lock().unwrap();
        let last = st.reports.get(&pack_abs).cloned();
        if let Some((s, r)) = &last {
            if *s == sig {
                return (Some(r.clone()), false);
            }
        }
        let queued = st.wanted.as_ref().is_some_and(|j| j.pack_abs == pack_abs && j.sig == sig);
        if st.in_flight.as_ref() != Some(&(pack_abs.clone(), sig)) && !queued {
            st.wanted = Some(Job {
                ctx: ctx.clone(),
                root: root.to_path_buf(),
                pack: pack.to_string(),
                pack_abs,
                sig,
                args: args.to_vec(),
            });
            if !st.running {
                st.running = true;
                let state = self.state.clone();
                thread::spawn(move || worker(state));
            }
        }
        (last.map(|(_, r)| r), true)
    }
}

fn worker(state: Arc<Mutex<ProbeState>>) {
    loop {
        let job = {
            let mut st = state.lock().unwrap();
            match st.wanted.take() {
                Some(j) => {
                    st.in_flight = Some((j.pack_abs.clone(), j.sig));
                    j
                }
                None => {
                    st.running = false;
                    st.in_flight = None;
                    return;
                }
            }
        };
        let stamp = {
            let mut h = DefaultHasher::new();
            job.pack_abs.hash(&mut h);
            mtime(&job.pack_abs).hash(&mut h);
            mtime(&engine_exe(&job.root)).hash(&mut h);
            h.finish()
        };
        let report = run_job(&job.root, &job.pack, &job.args, |arg_text, run| {
            let key = (stamp, arg_text.to_string());
            if let Some(r) = state.lock().unwrap().flag_cache.get(&key).cloned() {
                return r;
            }
            let r = run();
            state.lock().unwrap().flag_cache.insert(key, r.clone());
            r
        });
        let mut st = state.lock().unwrap();
        st.reports.insert(job.pack_abs.clone(), (job.sig, report));
        st.in_flight = None;
        job.ctx.request_repaint();
    }
}

fn run_job(
    root: &Path,
    pack: &str,
    args: &[EngineArg],
    mut cached: impl FnMut(&str, &dyn Fn() -> Result<(), String>) -> Result<(), String>,
) -> PackReport {
    let exe = engine_exe(root);
    let mut rep = PackReport::default();
    if !exe.exists() {
        rep.error = format!("Engine not found at {}", exe.display());
        return rep;
    }
    let mut accepted: Vec<String> = Vec::new();
    for (flag, val, own) in args {
        let mut words = vec![format!("--{flag}")];
        words.extend(val.iter().cloned());
        let text = words.join(" ");
        let res = cached(&text, &|| {
            let mut a: Vec<String> = vec!["--model".into(), pack.into(), "--gpu-plan".into()];
            a.extend(words.iter().cloned());
            a.push("--help".into());
            match run_engine(root, &exe, &a) {
                Ok((0, _)) => Ok(()),
                Ok((code, out)) => Err(first_error(&out).unwrap_or_else(|| format!("exit code {code}"))),
                Err(e) => Err(e),
            }
        });
        match res {
            Ok(()) => accepted.extend(words),
            Err(e) if e.starts_with("--model") || e.contains("cannot open") => {
                rep.error = e;
                return rep;
            }
            Err(e) if *own => {
                rep.rejected.insert(flag.clone(), e);
            }
            Err(_) => {}
        }
    }

    let mut a: Vec<String> = vec!["--model".into(), pack.into(), "--gpu-plan".into()];
    a.extend(accepted);
    match run_engine(root, &exe, &a) {
        Ok((_, out)) => match out.lines().rev().find(|l| l.trim_start().starts_with('{')) {
            Some(line) => parse_plan(line, &mut rep),
            None => rep.error = first_error(&out).unwrap_or_else(|| "The planner printed no report.".into()),
        },
        Err(e) => rep.error = e,
    }
    rep
}

fn parse_plan(line: &str, rep: &mut PackReport) {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        rep.error = "The planner's report is not valid JSON.".into();
        return;
    };
    let s = |p: &str| v.pointer(p).and_then(Value::as_str).unwrap_or_default().to_string();
    let list = |p: &str| -> Vec<String> {
        v.pointer(p)
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
            .unwrap_or_default()
    };
    rep.arch = s("/arch");
    rep.kv_supported = list("/kv/supported");
    rep.kv_default = s("/kv/default");
    rep.kv_experimental = list("/kv/experimental");
    rep.verdict = s("/memory/verdict");
    rep.why = s("/memory/why");
    rep.warning = s("/warning");
    let err = s("/error");
    if !err.is_empty() {
        rep.error = err;
    }
}

fn first_error(out: &str) -> Option<String> {
    out.lines()
        .find_map(|l| l.split_once("error: ").map(|(_, rest)| rest.trim().to_string()))
}

/// Runs the engine with a hidden window and a 60 s limit; returns (exit code, stdout+stderr).
fn run_engine(root: &Path, exe: &Path, args: &[String]) -> Result<(i32, String), String> {
    let mut cmd = Command::new(exe);
    cmd.args(args).current_dir(root).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let mut child = cmd.spawn().map_err(|e| format!("Cannot run {}: {e}", exe.display()))?;
    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    let out_t = thread::spawn(move || {
        let mut s = String::new();
        if let Some(p) = out_pipe.as_mut() {
            let _ = std::io::Read::read_to_string(p, &mut s);
        }
        s
    });
    let err_t = thread::spawn(move || {
        let mut s = String::new();
        if let Some(p) = err_pipe.as_mut() {
            let _ = std::io::Read::read_to_string(p, &mut s);
        }
        s
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if start.elapsed() > Duration::from_secs(60) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("The engine check timed out after 60 s.".into());
            }
            Ok(None) => thread::sleep(Duration::from_millis(15)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let mut text = out_t.join().unwrap_or_default();
    text.push('\n');
    text.push_str(&err_t.join().unwrap_or_default());
    Ok((status.code().unwrap_or(-1), text))
}

/// The engine words a model entry produces: shared `[engine]` values overlaid by the entry's own,
/// limited to flags the installed binary lists. Values the server rewrites (switches it reads
/// itself, lists) are left out because the engine would judge a different spelling.
pub fn engine_args(schema: &DiscoveredSchema, shared: &Map<String, Value>, entry: &Map<String, Value>) -> Vec<EngineArg> {
    let mut merged: BTreeMap<&String, (&Value, bool)> = shared.iter().map(|(k, v)| (k, (v, false))).collect();
    merged.extend(entry.iter().map(|(k, v)| (k, (v, true))));
    let mut out = Vec::new();
    for (k, (v, own)) in merged {
        if !schema.engine_flags.contains(k.as_str()) || is_cli_only_engine_flag(k) {
            continue;
        }
        match v {
            Value::Bool(true) if !schema.server_keys.contains(k.as_str()) => out.push((k.clone(), None, own)),
            Value::Number(n) => out.push((k.clone(), Some(n.to_string()), own)),
            Value::String(s) if !s.trim().is_empty() => out.push((k.clone(), Some(s.clone()), own)),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Live check against an installed engine: `BASALT_ROOT=<dir> cargo test -- --ignored live_probe --nocapture`.
    #[test]
    #[ignore]
    fn live_probe_real_config() {
        let Ok(root) = std::env::var("BASALT_ROOT") else {
            eprintln!("set BASALT_ROOT to a Basalt folder with basalt_config.json");
            return;
        };
        let root = PathBuf::from(root);
        let schema = crate::schema::discover_schema(&root);
        let cfg: Value = serde_json::from_str(&std::fs::read_to_string(root.join("basalt_config.json")).unwrap()).unwrap();
        let shared = cfg.get("engine").and_then(Value::as_object).cloned().unwrap_or_default();
        for m in cfg["models"].as_array().unwrap() {
            let entry = m.as_object().unwrap();
            let pack = entry["model"].as_str().unwrap();
            let args = engine_args(&schema, &shared, entry);
            let t = std::time::Instant::now();
            let rep = run_job(&root, pack, &args, |_, f| f());
            println!(
                "{pack}\n  {:.1}s arch={} kv={:?} verdict={} why={} err={} rejected={:?}",
                t.elapsed().as_secs_f32(), rep.arch, rep.kv_supported, rep.verdict, rep.why, rep.error, rep.rejected
            );
        }
    }
    use serde_json::json;

    #[test]
    fn engine_args_merge_shared_and_skip_server_and_cli_only_keys() {
        let mut schema = DiscoveredSchema::default();
        for k in ["kv", "max-context", "vram-reserve-mib", "prompt-cache", "kv-pool", "gpu", "spec", "control-vectors"] {
            schema.engine_flags.insert(k.into());
        }
        schema.server_keys.insert("kv-pool".into());
        let shared = json!({"vram-reserve-mib": 400, "kv": "int8", "spec": 8}).as_object().unwrap().clone();
        let entry = json!({
            "model": "models/x.basalt", "gpu": "0", "kv": "nvfp4", "max-context": 131072,
            "prompt-cache": true, "kv-pool": true, "fit-max-tokens": true, "spec": "",
            "control-vectors": ["a.gguf"]
        })
        .as_object()
        .unwrap()
        .clone();
        let args = engine_args(&schema, &shared, &entry);
        assert_eq!(
            args,
            vec![
                ("kv".to_string(), Some("nvfp4".to_string()), true),
                ("max-context".to_string(), Some("131072".to_string()), true),
                ("prompt-cache".to_string(), None, true),
                ("vram-reserve-mib".to_string(), Some("400".to_string()), false),
            ]
        );
    }

    #[test]
    fn plan_report_parses_kv_and_verdict() {
        let mut rep = PackReport::default();
        parse_plan(
            r#"{"arch":"museglimmer","kv":{"supported":["fp16","nvfp4"],"default":"fp16","experimental":[]},"warning":"","error":"","memory":{"verdict":"no","why":"--max-context 131072 needs 2861 MiB, 1356 MiB available"}}"#,
            &mut rep,
        );
        assert_eq!(rep.arch, "museglimmer");
        assert_eq!(rep.kv_supported, vec!["fp16", "nvfp4"]);
        assert_eq!(rep.verdict, "no");
        assert!(rep.why.contains("2861 MiB"));
        assert_eq!(first_error("x\nbasalt: error: unknown argument: --mtp-max-t\n"), Some("unknown argument: --mtp-max-t".into()));
    }
}
