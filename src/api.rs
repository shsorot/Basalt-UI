#![allow(dead_code)]
use serde::{Deserialize, Deserializer};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: Deserializer<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ModelStatusValue {
    #[serde(default, deserialize_with = "null_as_default")]
    pub value: String,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ModelMeta {
    #[serde(default, deserialize_with = "null_as_default")]
    pub n_ctx: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ModelArch {
    #[serde(default, deserialize_with = "null_as_default")]
    pub input_modalities: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ServedModel {
    #[serde(default, deserialize_with = "null_as_default")]
    pub id: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub status: ModelStatusValue,
    #[serde(default, deserialize_with = "null_as_default")]
    pub asleep: bool,
    #[serde(default, deserialize_with = "null_as_default")]
    pub meta: ModelMeta,
    #[serde(default, deserialize_with = "null_as_default")]
    pub architecture: ModelArch,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct GpuInfo {
    #[serde(default, deserialize_with = "null_as_default")]
    pub name: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub used_mib: f64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub total_mib: f64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub util_pct: f64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub temp_c: f64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub power_w: f64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RamInfo {
    #[serde(default, deserialize_with = "null_as_default")]
    pub used_gib: f64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub total_gib: f64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct MachineInfo {
    #[serde(default)]
    pub gpu: Option<GpuInfo>,
    #[serde(default)]
    pub ram: Option<RamInfo>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct StatusContext {
    #[serde(default, deserialize_with = "null_as_default")]
    pub native: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub max_positions: u64,
    #[serde(default)]
    pub elastic_kv_ceiling: Option<u64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct LastTimings {
    #[serde(default, deserialize_with = "null_as_default")]
    pub cache_n: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub prompt_n: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub prompt_ms: f64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub prompt_per_second: f64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub predicted_n: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub predicted_ms: f64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub predicted_per_second: f64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub draft_n: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub draft_n_accepted: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct LoadProgress {
    #[serde(default)]
    pub percent: Option<f64>,
    #[serde(default)]
    pub gib: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct V1Status {
    #[serde(default)]
    pub service: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub loaded: bool,
    #[serde(default, deserialize_with = "null_as_default")]
    pub loading: bool,
    #[serde(default, deserialize_with = "null_as_default")]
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
    #[serde(default, deserialize_with = "null_as_default")]
    pub models: Vec<ServedModel>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ExpertsMap {
    #[serde(default, deserialize_with = "null_as_default")]
    pub total: usize,
    #[serde(default, deserialize_with = "null_as_default")]
    pub tier: Vec<u8>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub routed: Vec<f32>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub recent: Vec<f32>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SpillInfo {
    #[serde(default, deserialize_with = "null_as_default")]
    pub experts: u64,
    #[serde(default, deserialize_with = "null_as_default")]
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
    #[serde(default, deserialize_with = "null_as_default")]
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
    #[serde(default, deserialize_with = "null_as_default")]
    pub tok_s: Vec<Option<f32>>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub prefill_tok_s_mean: Vec<Option<f32>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RecentRequest {
    #[serde(default, deserialize_with = "null_as_default")]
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
    #[serde(default, deserialize_with = "null_as_default")]
    pub requests: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub prompt: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub written: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub reused: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct MetricsSnapshot {
    #[serde(default, deserialize_with = "null_as_default")]
    pub live: LiveMetrics,
    #[serde(default, deserialize_with = "null_as_default")]
    pub history: HistorySeries,
    #[serde(default, deserialize_with = "null_as_default")]
    pub engine: EngineMetrics,
    #[serde(default)]
    pub experts_map: Option<ExpertsMap>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub requests: Vec<RecentRequest>,
    #[serde(default)]
    pub totals: Option<TotalsMetrics>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SlotInfo {
    #[serde(default, deserialize_with = "null_as_default")]
    pub id: usize,
    #[serde(default, deserialize_with = "null_as_default")]
    pub is_processing: bool,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub api: Option<String>,
    #[serde(default)]
    pub tok_s: Option<f64>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub ctx_used: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub n_ctx: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub generated: u64,
    #[serde(default, deserialize_with = "null_as_default")]
    pub drafts_offered: u64,
    #[serde(default, deserialize_with = "null_as_default")]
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
    #[serde(default, deserialize_with = "null_as_default")]
    pub id: u64,
    #[serde(default)]
    pub level: Option<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub text: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct ApiLogsResp {
    #[serde(default, deserialize_with = "null_as_default")]
    lines: Vec<ApiLogLine>,
    #[serde(default, deserialize_with = "null_as_default")]
    last: u64,
}

#[derive(Debug, Clone)]
pub struct TelemetryState {
    pub online: bool,
    pub foreign_service: Option<String>,
    pub status: Option<V1Status>,
    pub metrics: Option<MetricsSnapshot>,
    pub slots: Vec<SlotInfo>,
    pub server_logs: VecDeque<ApiLogLine>,
    pub last_log_id: u64,
    pub action_message: Option<String>,
    pub action_model: Option<String>,
    pub action_is_error: bool,
    pub action_updated_at: Option<Instant>,
    pub action_busy: bool,
}

impl Default for TelemetryState {
    fn default() -> Self {
        Self {
            online: false,
            foreign_service: None,
            status: None,
            metrics: None,
            slots: Vec::new(),
            server_logs: VecDeque::with_capacity(600),
            last_log_id: 0,
            action_message: None,
            action_model: None,
            action_is_error: false,
            action_updated_at: None,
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
                Ok(resp) if resp.status().is_success() || resp.status().as_u16() == 503 => {
                    let is_starting_503 = resp.status().as_u16() == 503;
                    let raw_val = resp.json::<serde_json::Value>().ok();
                    let svc = raw_val
                        .as_ref()
                        .and_then(|v| v.get("service"))
                        .and_then(|s| s.as_str())
                        .unwrap_or("");
                    if !svc.eq_ignore_ascii_case("basalt") {
                        service_verified.store(false, Ordering::SeqCst);
                        let mut st = state.lock().unwrap();
                        st.online = false;
                        st.foreign_service = if !svc.is_empty() {
                            Some(svc.to_string())
                        } else if !is_starting_503 {
                            Some("non-Basalt server".into())
                        } else {
                            None
                        };
                        st.status = None;
                        st.metrics = None;
                        st.slots.clear();
                        drop(st);
                        thread::sleep(Duration::from_millis(1200));
                        continue;
                    }

                    service_verified.store(true, Ordering::SeqCst);
                    let parsed_status = raw_val
                        .and_then(|v| serde_json::from_value::<V1Status>(v).ok())
                        .or_else(|| {
                            Some(V1Status {
                                service: Some("basalt".into()),
                                loading: is_starting_503,
                                ..Default::default()
                            })
                        });

                    if is_starting_503 {
                        let mut st = state.lock().unwrap();
                        st.online = true;
                        st.foreign_service = None;
                        st.status = parsed_status;
                        drop(st);
                        thread::sleep(Duration::from_millis(1000));
                        continue;
                    }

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
                    st.foreign_service = None;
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
                    let health_val = client
                        .get(format!("{url}/api/health"))
                        .send()
                        .ok()
                        .and_then(|r| r.json::<serde_json::Value>().ok());
                    let health_svc = health_val
                        .as_ref()
                        .and_then(|v| v.get("service"))
                        .and_then(|s| s.as_str());
                    let is_basalt = health_svc.map(|s| s.eq_ignore_ascii_case("basalt")).unwrap_or(false);
                    service_verified.store(is_basalt, Ordering::SeqCst);
                    let mut st = state.lock().unwrap();
                    st.online = is_basalt;
                    st.foreign_service = if !is_basalt {
                        health_svc.map(|s| s.to_string())
                    } else {
                        None
                    };
                    if !is_basalt {
                        st.status = None;
                        st.metrics = None;
                        st.slots.clear();
                    }
                }
            }

            thread::sleep(Duration::from_millis(1000));
        }
    });
}

pub fn extract_error_detail(body: &str) -> String {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let extracted = serde_json::from_str::<serde_json::Value>(trimmed)
        .ok()
        .and_then(|v| {
            v.get("error")
                .and_then(|e| e.get("message").or_else(|| e.as_str().map(|_| e)))
                .and_then(|m| m.as_str())
                .or_else(|| v.get("message").and_then(|m| m.as_str()))
                .or_else(|| v.get("reason").and_then(|m| m.as_str()))
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| trimmed.to_string());

    let single_line: String = extracted
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    const MAX_CHARS: usize = 600;
    if single_line.chars().count() > MAX_CHARS {
        let mut out: String = single_line.chars().take(MAX_CHARS).collect();
        out.push('…');
        out
    } else {
        single_line
    }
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
        st.action_is_error = false;
        st.action_message = Some(format!("{label}..."));
        st.action_model = body.get("model").and_then(serde_json::Value::as_str).map(String::from);
        st.action_updated_at = Some(Instant::now());
    }
    thread::spawn(move || {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(300))
            .build();
        let (msg, is_error) = match client {
            Ok(c) => {
                let url = format!("{}{}", base_url.trim_end_matches('/'), endpoint);
                match c.post(url).json(&body).send() {
                    Ok(resp) => {
                        let code = resp.status();
                        let txt = resp.text().unwrap_or_default();
                        if code.is_success() {
                            (format!("{label}: OK"), false)
                        } else {
                            let detail = extract_error_detail(&txt);
                            let formatted = if detail.is_empty() {
                                format!("{label} failed (HTTP {})", code.as_u16())
                            } else {
                                format!("{label} failed (HTTP {}): {detail}", code.as_u16())
                            };
                            (formatted, true)
                        }
                    }
                    Err(e) => (format!("{label} error: {e}"), true),
                }
            }
            Err(e) => (format!("HTTP client error: {e}"), true),
        };
        let mut st = state.lock().unwrap();
        st.action_busy = false;
        st.action_is_error = is_error;
        st.action_message = Some(msg);
        st.action_updated_at = Some(Instant::now());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v1_status_handles_null_numeric_fields() {
        let payload = r#"{
            "service": "basalt",
            "model": "Qwen4-35B-A3B",
            "loaded": true,
            "loading": false,
            "context": { "native": null, "max_positions": 1048576, "elastic_kv_ceiling": null },
            "machine": {
                "gpu": { "name": "Test GPU", "used_mib": 12000, "total_mib": 16303, "util_pct": null, "temp_c": null, "power_w": null },
                "ram": { "used_gib": 14.2, "total_gib": null }
            },
            "models": [
                { "id": "Qwen4-35B-A3B", "status": { "value": "loaded" }, "asleep": null, "meta": { "n_ctx": null } }
            ]
        }"#;
        let parsed: V1Status = serde_json::from_str(payload).expect("must parse null fields");
        assert_eq!(parsed.service.as_deref(), Some("basalt"));
        assert!(parsed.loaded);
        assert_eq!(parsed.machine.unwrap().gpu.unwrap().power_w, 0.0);
    }

    #[test]
    fn extract_error_detail_unwraps_json_and_handles_unicode() {
        let json_err = r#"{"error": {"type": "server_error", "message": "Model did not start:\n  bad flag"}}"#;
        assert_eq!(extract_error_detail(json_err), "Model did not start: bad flag");

        let unicode_long = "é—·".repeat(300);
        let out = extract_error_detail(&unicode_long);
        assert!(out.ends_with('…'));
        assert_eq!(out.chars().count(), 601);

        assert_eq!(extract_error_detail("   "), "");
    }
}
