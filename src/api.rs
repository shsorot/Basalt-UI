#![allow(dead_code)]
use serde::Deserialize;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ModelStatusValue {
    #[serde(default)]
    pub value: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ModelMeta {
    #[serde(default)]
    pub n_ctx: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ModelArch {
    #[serde(default)]
    pub input_modalities: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ServedModel {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub status: ModelStatusValue,
    #[serde(default)]
    pub asleep: bool,
    #[serde(default)]
    pub meta: ModelMeta,
    #[serde(default)]
    pub architecture: ModelArch,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct GpuInfo {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub used_mib: f64,
    #[serde(default)]
    pub total_mib: f64,
    #[serde(default)]
    pub util_pct: f64,
    #[serde(default)]
    pub temp_c: f64,
    #[serde(default)]
    pub power_w: f64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RamInfo {
    #[serde(default)]
    pub used_gib: f64,
    #[serde(default)]
    pub total_gib: f64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct MachineInfo {
    pub gpu: Option<GpuInfo>,
    pub ram: Option<RamInfo>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct StatusContext {
    #[serde(default)]
    pub native: u64,
    #[serde(default)]
    pub max_positions: u64,
    pub elastic_kv_ceiling: Option<u64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct LastTimings {
    #[serde(default)]
    pub cache_n: u64,
    #[serde(default)]
    pub prompt_n: u64,
    #[serde(default)]
    pub prompt_ms: f64,
    #[serde(default)]
    pub prompt_per_second: f64,
    #[serde(default)]
    pub predicted_n: u64,
    #[serde(default)]
    pub predicted_ms: f64,
    #[serde(default)]
    pub predicted_per_second: f64,
    #[serde(default)]
    pub draft_n: u64,
    #[serde(default)]
    pub draft_n_accepted: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct LoadProgress {
    pub percent: Option<f64>,
    pub gib: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct V1Status {
    #[serde(default)]
    pub service: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub loaded: bool,
    #[serde(default)]
    pub loading: bool,
    #[serde(default)]
    pub asleep: bool,
    #[serde(default)]
    pub engine: Option<String>,
    #[serde(default)]
    pub uptime_s: Option<f64>,
    #[serde(default)]
    pub load: Option<LoadProgress>,
    #[serde(default)]
    pub context: Option<StatusContext>,
    #[serde(default)]
    pub last_timings: Option<LastTimings>,
    #[serde(default)]
    pub machine: Option<MachineInfo>,
    #[serde(default)]
    pub models: Vec<ServedModel>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ExpertsMap {
    #[serde(default)]
    pub total: usize,
    #[serde(default)]
    pub tier: Vec<u8>,
    #[serde(default)]
    pub routed: Vec<f32>,
    #[serde(default)]
    pub recent: Vec<f32>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SpillInfo {
    #[serde(default)]
    pub experts: u64,
    #[serde(default)]
    pub bytes: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct EngineMetrics {
    #[serde(default)]
    pub commit: Option<String>,
    #[serde(default)]
    pub expert_slots: Option<u64>,
    #[serde(default)]
    pub expert_total: Option<u64>,
    #[serde(default)]
    pub spill: Option<SpillInfo>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct LiveMetrics {
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub phase: Option<String>,
    #[serde(default)]
    pub tok_s: Option<f64>,
    #[serde(default)]
    pub prefill_tok_s_mean: Option<f64>,
    #[serde(default)]
    pub queued: Option<u64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct HistorySeries {
    #[serde(default)]
    pub tok_s: Vec<Option<f32>>,
    #[serde(default)]
    pub prefill_tok_s_mean: Vec<Option<f32>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RecentRequest {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub time: Option<f64>,
    #[serde(default)]
    pub prompt_tokens: Option<u64>,
    #[serde(default)]
    pub reused: Option<u64>,
    #[serde(default)]
    pub output_tokens: Option<u64>,
    #[serde(default)]
    pub prompt_ms: Option<f64>,
    #[serde(default)]
    pub decode_tok_s: Option<f64>,
    #[serde(default)]
    pub hit_rate: Option<f64>,
    #[serde(default)]
    pub pcie_share: Option<f64>,
    #[serde(default)]
    pub ssd_share: Option<f64>,
    #[serde(default)]
    pub ttft_s: Option<f64>,
    #[serde(default)]
    pub end: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct TotalsMetrics {
    #[serde(default)]
    pub requests: u64,
    #[serde(default)]
    pub prompt: u64,
    #[serde(default)]
    pub written: u64,
    #[serde(default)]
    pub reused: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct MetricsSnapshot {
    #[serde(default)]
    pub live: LiveMetrics,
    #[serde(default)]
    pub history: HistorySeries,
    #[serde(default)]
    pub engine: EngineMetrics,
    #[serde(default)]
    pub experts_map: Option<ExpertsMap>,
    #[serde(default)]
    pub requests: Vec<RecentRequest>,
    #[serde(default)]
    pub totals: Option<TotalsMetrics>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SlotInfo {
    #[serde(default)]
    pub id: usize,
    #[serde(default)]
    pub is_processing: bool,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub api: Option<String>,
    #[serde(default)]
    pub tok_s: Option<f64>,
    #[serde(default)]
    pub ctx_used: u64,
    #[serde(default)]
    pub n_ctx: u64,
    #[serde(default)]
    pub generated: u64,
    #[serde(default)]
    pub drafts_offered: u64,
    #[serde(default)]
    pub drafts_accepted: u64,
    #[serde(default)]
    pub draft_len: Option<f64>,
    #[serde(default)]
    pub reused: Option<u64>,
    #[serde(default)]
    pub prompt_tokens: Option<u64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ApiLogLine {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub level: Option<String>,
    #[serde(default)]
    pub text: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct ApiLogsResp {
    #[serde(default)]
    lines: Vec<ApiLogLine>,
    #[serde(default)]
    last: u64,
}

#[derive(Debug, Clone)]
pub struct TelemetryState {
    pub online: bool,
    pub status: Option<V1Status>,
    pub metrics: Option<MetricsSnapshot>,
    pub slots: Vec<SlotInfo>,
    pub server_logs: VecDeque<ApiLogLine>,
    pub last_log_id: u64,
    pub action_message: Option<String>,
    pub action_busy: bool,
}

impl Default for TelemetryState {
    fn default() -> Self {
        Self {
            online: false,
            status: None,
            metrics: None,
            slots: Vec::new(),
            server_logs: VecDeque::with_capacity(600),
            last_log_id: 0,
            action_message: None,
            action_busy: false,
        }
    }
}

pub fn spawn_poller(
    base_url: Arc<Mutex<String>>,
    state: Arc<Mutex<TelemetryState>>,
    service_verified: Arc<std::sync::atomic::AtomicBool>,
) {
    use std::sync::atomic::Ordering;
    thread::spawn(move || {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_millis(2500))
            .build()
            .expect("http client");

        loop {
            let url = { base_url.lock().unwrap().trim_end_matches('/').to_string() };
            let status_res = client.get(format!("{url}/v1/status")).send();

            match status_res {
                Ok(resp) if resp.status().is_success() => {
                    let parsed_status = resp.json::<V1Status>().ok();
                    let svc = parsed_status.as_ref().and_then(|s| s.service.as_deref()).unwrap_or("");
                    if !svc.eq_ignore_ascii_case("basalt") {
                        service_verified.store(false, Ordering::SeqCst);
                        let mut st = state.lock().unwrap();
                        st.online = false;
                        st.status = None;
                        st.metrics = None;
                        st.slots.clear();
                        thread::sleep(Duration::from_millis(1200));
                        continue;
                    }
                    service_verified.store(true, Ordering::SeqCst);
                    let metrics = client
                        .get(format!("{url}/metrics"))
                        .send()
                        .ok()
                        .and_then(|r| if r.status().is_success() { r.json::<MetricsSnapshot>().ok() } else { None });
                    let slots = client
                        .get(format!("{url}/slots"))
                        .send()
                        .ok()
                        .and_then(|r| if r.status().is_success() { r.json::<Vec<SlotInfo>>().ok() } else { None })
                        .unwrap_or_default();

                    let after = { state.lock().unwrap().last_log_id };
                    let logs_url = if after > 0 {
                        format!("{url}/api/logs?after={after}")
                    } else {
                        format!("{url}/api/logs?limit=150")
                    };
                    let new_logs = client
                        .get(logs_url)
                        .send()
                        .ok()
                        .and_then(|r| if r.status().is_success() { r.json::<ApiLogsResp>().ok() } else { None });

                    let mut st = state.lock().unwrap();
                    st.online = true;
                    st.status = parsed_status;
                    st.metrics = metrics;
                    st.slots = slots;
                    if let Some(lg) = new_logs {
                        if lg.last < st.last_log_id {
                            st.server_logs.clear();
                        }
                        st.last_log_id = lg.last;
                        for line in lg.lines {
                            if st.server_logs.len() >= 1000 {
                                st.server_logs.pop_front();
                            }
                            st.server_logs.push_back(line);
                        }
                    }
                }
                _ => {
                    service_verified.store(false, Ordering::SeqCst);
                    let mut st = state.lock().unwrap();
                    st.online = false;
                    st.status = None;
                    st.metrics = None;
                    st.slots.clear();
                }
            }

            thread::sleep(Duration::from_millis(1000));
        }
    });
}

pub fn post_control_async(
    base_url: String,
    endpoint: &'static str,
    body: serde_json::Value,
    state: Arc<Mutex<TelemetryState>>,
    label: String,
) {
    {
        let mut st = state.lock().unwrap();
        st.action_busy = true;
        st.action_message = Some(format!("{label}..."));
    }
    thread::spawn(move || {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(300))
            .build();
        let msg = match client {
            Ok(c) => {
                let url = format!("{}{}", base_url.trim_end_matches('/'), endpoint);
                match c.post(url).json(&body).send() {
                    Ok(resp) => {
                        let code = resp.status();
                        let txt = resp.text().unwrap_or_default();
                        if code.is_success() {
                            format!("{label}: OK")
                        } else {
                            format!("{label} failed (HTTP {code}): {}", &txt[..txt.len().min(180)])
                        }
                    }
                    Err(e) => format!("{label} error: {e}"),
                }
            }
            Err(e) => format!("HTTP client error: {e}"),
        };
        let mut st = state.lock().unwrap();
        st.action_busy = false;
        st.action_message = Some(msg);
    });
}
