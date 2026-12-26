#![allow(dead_code)]
use crate::config_mgr::{inspect_basalt_pack, BasaltPackMeta};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex,
};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

pub fn hf_repo_url(repo_id: &str) -> String {
    format!("https://huggingface.co/{}", repo_id.trim().trim_start_matches('/'))
}

#[derive(Debug, Clone, Deserialize)]
pub struct HfRepoSummary {
    pub id: String,
    #[serde(default)]
    pub downloads: u64,
    #[serde(default)]
    pub likes: u64,
    #[serde(default, rename = "lastModified")]
    pub last_modified: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct HfLfsInfo {
    #[serde(default)]
    sha256: String,
    #[serde(default)]
    size: u64,
}

#[derive(Debug, Clone, Deserialize)]
struct HfSiblingRaw {
    rfilename: String,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    lfs: Option<HfLfsInfo>,
}

#[derive(Debug, Clone, Deserialize)]
struct HfRepoDetailRaw {
    id: String,
    #[serde(default)]
    siblings: Vec<HfSiblingRaw>,
    #[serde(default)]
    downloads: u64,
    #[serde(default)]
    likes: u64,
    #[serde(default, rename = "lastModified")]
    last_modified: String,
    #[serde(default)]
    gated: Option<Value>,
    #[serde(default, rename = "cardData")]
    card_data: Option<Value>,
    #[serde(default)]
    tags: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct HfRepoCardMeta {
    pub license: Option<String>,
    pub base_model: Option<String>,
    pub quantized_by: Option<String>,
    pub gated: bool,
    pub last_modified: Option<String>,
    pub downloads: u64,
    pub likes: u64,
    pub tags: Vec<String>,
    pub readme_filename: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct HfModelCard {
    pub repo_id: String,
    pub meta: HfRepoCardMeta,
    pub readme_markdown: Option<String>,
    pub readme_error: Option<String>,
    pub readme_loading: bool,
}

fn value_first_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() { None } else { Some(t.to_string()) }
        }
        Value::Array(arr) => arr.iter().find_map(value_first_string),
        _ => None,
    }
}

fn extract_card_meta(detail: &HfRepoDetailRaw) -> HfRepoCardMeta {
    let card = detail.card_data.as_ref().and_then(|v| v.as_object());
    let license = card
        .and_then(|c| c.get("license"))
        .and_then(value_first_string);
    let base_model = card
        .and_then(|c| c.get("base_model"))
        .and_then(value_first_string);
    let quantized_by = card
        .and_then(|c| c.get("quantized_by"))
        .and_then(value_first_string);
    let gated = match detail.gated.as_ref() {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => {
            let low = s.trim().to_ascii_lowercase();
            !low.is_empty() && low != "false" && low != "none"
        }
        _ => false,
    };
    let last_modified = {
        let t = detail.last_modified.trim();
        if t.is_empty() {
            None
        } else {
            Some(t.split('T').next().unwrap_or(t).to_string())
        }
    };
    let readme_filename = detail
        .siblings
        .iter()
        .find(|s| s.rfilename.eq_ignore_ascii_case("README.md"))
        .map(|s| s.rfilename.clone());

    HfRepoCardMeta {
        license,
        base_model,
        quantized_by,
        gated,
        last_modified,
        downloads: detail.downloads,
        likes: detail.likes,
        tags: detail.tags.clone(),
        readme_filename,
    }
}

#[derive(Debug, Clone)]
pub struct HfBasaltFile {
    pub repo_id: String,
    pub filename: String,
    pub size_bytes: u64,
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct DownloadState {
    pub active: bool,
    pub repo_id: String,
    pub filename: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub speed_mib_s: f64,
    pub phase: String,
    pub finished_path: Option<PathBuf>,
    pub error: Option<String>,
}

pub struct HfManager {
    pub searching: Arc<AtomicBool>,
    pub repos: Arc<Mutex<Vec<HfRepoSummary>>>,
    pub search_error: Arc<Mutex<Option<String>>>,

    pub inspecting: Arc<AtomicBool>,
    pub inspect_seq: Arc<AtomicU64>,
    pub selected_repo: Arc<Mutex<Option<String>>>,
    pub repo_files: Arc<Mutex<Vec<HfBasaltFile>>>,
    pub repo_card: Arc<Mutex<Option<HfModelCard>>>,
    pub repo_cache: Arc<Mutex<HashMap<String, (Vec<HfBasaltFile>, HfModelCard)>>>,

    pub download: Arc<Mutex<DownloadState>>,
    pub cancel_download: Arc<AtomicBool>,
}

impl Default for HfManager {
    fn default() -> Self {
        Self {
            searching: Arc::new(AtomicBool::new(false)),
            repos: Arc::new(Mutex::new(Vec::new())),
            search_error: Arc::new(Mutex::new(None)),
            inspecting: Arc::new(AtomicBool::new(false)),
            inspect_seq: Arc::new(AtomicU64::new(0)),
            selected_repo: Arc::new(Mutex::new(None)),
            repo_files: Arc::new(Mutex::new(Vec::new())),
            repo_card: Arc::new(Mutex::new(None)),
            repo_cache: Arc::new(Mutex::new(HashMap::new())),
            download: Arc::new(Mutex::new(DownloadState::default())),
            cancel_download: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl HfManager {
    pub fn search(&self, query: String, basalt_only: bool, sort: &str) {
        if self.searching.swap(true, Ordering::SeqCst) {
            return;
        }
        let searching = self.searching.clone();
        let repos_arc = self.repos.clone();
        let err_arc = self.search_error.clone();
        let sort_s = sort.to_string();

        thread::spawn(move || {
            *err_arc.lock().unwrap() = None;
            let client = reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(25))
                .user_agent(concat!("Basalt-UI/", env!("CARGO_PKG_VERSION")))
                .build();

            let res = match client {
                Ok(c) => {
                    let mut params: Vec<(&str, String)> = vec![
                        ("sort", sort_s),
                        ("direction", "-1".to_string()),
                        ("limit", "40".to_string()),
                    ];
                    if basalt_only {
                        params.push(("filter", "basalt".to_string()));
                    }
                    let q = query.trim();
                    if !q.is_empty() {
                        params.push(("search", q.to_string()));
                    }
                    c.get("https://huggingface.co/api/models")
                        .query(&params)
                        .send()
                        .map_err(|e| e.to_string())
                        .and_then(|r| {
                            if r.status().is_success() {
                                r.json::<Vec<HfRepoSummary>>().map_err(|e| e.to_string())
                            } else {
                                Err(format!("Hugging Face HTTP {}", r.status()))
                            }
                        })
                }
                Err(e) => Err(e.to_string()),
            };

            match res {
                Ok(list) => *repos_arc.lock().unwrap() = list,
                Err(e) => *err_arc.lock().unwrap() = Some(e),
            }
            searching.store(false, Ordering::SeqCst);
        });
    }

    pub fn inspect_repo(&self, repo_id: String, hf_token: Option<String>) {
        let seq = self.inspect_seq.fetch_add(1, Ordering::SeqCst) + 1;
        *self.selected_repo.lock().unwrap() = Some(repo_id.clone());
        self.repo_files.lock().unwrap().clear();
        *self.search_error.lock().unwrap() = None;

        if let Some((cached_files, cached_card)) = self.repo_cache.lock().unwrap().get(&repo_id).cloned() {
            *self.repo_files.lock().unwrap() = cached_files;
            *self.repo_card.lock().unwrap() = Some(cached_card);
            self.inspecting.store(false, Ordering::SeqCst);
            return;
        }

        self.inspecting.store(true, Ordering::SeqCst);
        *self.repo_card.lock().unwrap() = Some(HfModelCard {
            repo_id: repo_id.clone(),
            readme_loading: true,
            ..Default::default()
        });

        let inspecting = self.inspecting.clone();
        let inspect_seq = self.inspect_seq.clone();
        let files_arc = self.repo_files.clone();
        let card_arc = self.repo_card.clone();
        let cache_arc = self.repo_cache.clone();
        let err_arc = self.search_error.clone();

        thread::spawn(move || {
            let client = reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(25))
                .user_agent(concat!("Basalt-UI/", env!("CARGO_PKG_VERSION")))
                .build();

            let url = format!("https://huggingface.co/api/models/{repo_id}?blobs=true");
            let token_trimmed = hf_token
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from);

            let res = client.as_ref().map_err(|e| e.to_string()).and_then(|c| {
                let mut req = c.get(&url);
                if let Some(ref tok) = token_trimmed {
                    req = req.header("Authorization", format!("Bearer {tok}"));
                }
                req.send().map_err(|e| e.to_string()).and_then(|r| {
                    if r.status().is_success() {
                        r.json::<HfRepoDetailRaw>().map_err(|e| e.to_string())
                    } else {
                        Err(format!("Repo inspect HTTP {}", r.status()))
                    }
                })
            });

            match res {
                Ok(detail) => {
                    let meta = extract_card_meta(&detail);
                    let readme_file = meta.readme_filename.clone();
                    let mut basalt_files: Vec<HfBasaltFile> = detail
                        .siblings
                        .into_iter()
                        .filter(|s| s.rfilename.ends_with(".basalt"))
                        .map(|s| {
                            let sz = s.lfs.as_ref().map(|l| l.size).or(s.size).unwrap_or(0);
                            let sha = s.lfs.and_then(|l| if l.sha256.is_empty() { None } else { Some(l.sha256) });
                            HfBasaltFile {
                                repo_id: detail.id.clone(),
                                filename: s.rfilename,
                                size_bytes: sz,
                                sha256: sha,
                            }
                        })
                        .collect();
                    basalt_files.sort_by(|a, b| a.filename.cmp(&b.filename));

                    let mut card = HfModelCard {
                        repo_id: repo_id.clone(),
                        meta,
                        readme_markdown: None,
                        readme_error: None,
                        readme_loading: readme_file.is_some(),
                    };

                    {
                        let mut files = files_arc.lock().unwrap();
                        if inspect_seq.load(Ordering::SeqCst) == seq {
                            *files = basalt_files.clone();
                            *card_arc.lock().unwrap() = Some(card.clone());
                            inspecting.store(false, Ordering::SeqCst);
                        }
                    }

                    // Fetch README.md in the same background worker (non-blocking for pack files)
                    if let Some(fname) = readme_file {
                        let readme_url = format!("https://huggingface.co/{repo_id}/raw/main/{fname}");
                        let readme_res = client.as_ref().map_err(|e| e.to_string()).and_then(|c| {
                            let mut req = c.get(&readme_url);
                            if let Some(ref tok) = token_trimmed {
                                req = req.header("Authorization", format!("Bearer {tok}"));
                            }
                            req.send().map_err(|e| e.to_string()).and_then(|r| {
                                if r.status().is_success() {
                                    const MAX_README_BYTES: u64 = 512 * 1024;
                                    let mut buf = Vec::new();
                                    r.take(MAX_README_BYTES)
                                        .read_to_end(&mut buf)
                                        .map_err(|e| e.to_string())?;
                                    Ok(String::from_utf8_lossy(&buf).into_owned())
                                } else {
                                    Err(format!("Model card HTTP {}", r.status()))
                                }
                            })
                        });
                        card.readme_loading = false;
                        match readme_res {
                            Ok(txt) => card.readme_markdown = Some(txt),
                            Err(e) => card.readme_error = Some(e),
                        }
                    }

                    cache_arc
                        .lock()
                        .unwrap()
                        .insert(repo_id.clone(), (basalt_files, card.clone()));
                    let mut current = card_arc.lock().unwrap();
                    if inspect_seq.load(Ordering::SeqCst) == seq {
                        *current = Some(card);
                    }
                }
                Err(e) => {
                    let mut files = files_arc.lock().unwrap();
                    if inspect_seq.load(Ordering::SeqCst) == seq {
                        *err_arc.lock().unwrap() = Some(e.clone());
                        files.clear();
                        *card_arc.lock().unwrap() = Some(HfModelCard {
                            repo_id: repo_id.clone(),
                            readme_error: Some(e),
                            readme_loading: false,
                            ..Default::default()
                        });
                        inspecting.store(false, Ordering::SeqCst);
                    }
                }
            }
        });
    }

    pub fn start_download(&self, file: HfBasaltFile, models_dir: PathBuf, hf_token: Option<String>) {
        {
            let st = self.download.lock().unwrap();
            if st.active {
                return;
            }
        }
        self.cancel_download.store(false, Ordering::SeqCst);
        let dl_arc = self.download.clone();
        let cancel = self.cancel_download.clone();

        {
            let mut st = dl_arc.lock().unwrap();
            *st = DownloadState {
                active: true,
                repo_id: file.repo_id.clone(),
                filename: file.filename.clone(),
                downloaded_bytes: 0,
                total_bytes: file.size_bytes,
                speed_mib_s: 0.0,
                phase: "Connecting...".to_string(),
                finished_path: None,
                error: None,
            };
        }

        thread::spawn(move || {
            let outcome = download_file_worker(&file, &models_dir, hf_token.as_deref(), &dl_arc, &cancel);
            let mut st = dl_arc.lock().unwrap();
            st.active = false;
            match outcome {
                Ok(final_path) => {
                    st.phase = if file.sha256.is_some() {
                        "Downloaded (SHA-256 verified)"
                    } else {
                        "Downloaded (no SHA-256 provided)"
                    }.into();
                    st.finished_path = Some(final_path);
                }
                Err(e) => {
                    st.phase = "Stopped".to_string();
                    st.error = Some(e);
                }
            }
        });
    }

    pub fn cancel_active_download(&self) {
        self.cancel_download.store(true, Ordering::SeqCst);
    }
}

fn download_file_worker(
    file: &HfBasaltFile,
    models_dir: &Path,
    hf_token: Option<&str>,
    dl_arc: &Arc<Mutex<DownloadState>>,
    cancel: &Arc<AtomicBool>,
) -> Result<PathBuf, String> {
    fs::create_dir_all(models_dir).map_err(|e| format!("Cannot create models dir: {e}"))?;

    let leaf = Path::new(&file.filename)
        .file_name()
        .ok_or_else(|| "Invalid filename".to_string())?;
    let final_path = models_dir.join(leaf);
    let part_path = models_dir.join(format!("{}.part", leaf.to_string_lossy()));

    let existing_len = part_path.metadata().map(|m| m.len()).unwrap_or(0);
    let url = format!("https://huggingface.co/{}/resolve/main/{}", file.repo_id, file.filename);

    let client = reqwest::blocking::Client::builder()
        .timeout(None)
        .connect_timeout(Duration::from_secs(30))
        .user_agent(concat!("Basalt-UI/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?;

    let mut req = client.get(&url);
    if let Some(tok) = hf_token {
        if !tok.trim().is_empty() {
            req = req.header("Authorization", format!("Bearer {}", tok.trim()));
        }
    }
    if existing_len > 0 {
        req = req.header("Range", format!("bytes={existing_len}-"));
    }

    let mut resp = req.send().map_err(|e| format!("Download request failed: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("Hugging Face returned HTTP {status}"));
    }

    let resumed = status == reqwest::StatusCode::PARTIAL_CONTENT && existing_len > 0;
    let total = if resumed {
        existing_len + resp.content_length().unwrap_or(0)
    } else {
        resp.content_length().unwrap_or(file.size_bytes)
    };

    let mut out = if resumed {
        OpenOptions::new()
            .append(true)
            .open(&part_path)
            .map_err(|e| format!("Cannot resume partial file: {e}"))?
    } else {
        File::create(&part_path).map_err(|e| format!("Cannot create partial file: {e}"))?
    };

    let mut downloaded = if resumed { existing_len } else { 0 };
    {
        let mut st = dl_arc.lock().unwrap();
        st.total_bytes = total.max(file.size_bytes);
        st.downloaded_bytes = downloaded;
        st.phase = if resumed { "Resuming download...".into() } else { "Downloading...".into() };
    }

    let mut buf = vec![0u8; 1024 * 1024]; // 1 MiB streaming buffer
    let mut last_tick = Instant::now();
    let mut bytes_since_tick: u64 = 0;

    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err("Cancelled by user (partial file kept for resume).".into());
        }
        let n = resp.read(&mut buf).map_err(|e| format!("Read stream error: {e}"))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).map_err(|e| format!("Disk write error: {e}"))?;
        downloaded += n as u64;
        bytes_since_tick += n as u64;

        let elapsed = last_tick.elapsed();
        if elapsed >= Duration::from_millis(350) {
            let speed = (bytes_since_tick as f64 / (1024.0 * 1024.0)) / elapsed.as_secs_f64();
            let mut st = dl_arc.lock().unwrap();
            st.downloaded_bytes = downloaded;
            st.speed_mib_s = speed;
            last_tick = Instant::now();
            bytes_since_tick = 0;
        }
    }
    out.flush().map_err(|e| e.to_string())?;
    drop(out);

    // Verify SHA-256 if Hugging Face LFS provided one
    if let Some(expected_sha) = &file.sha256 {
        {
            let mut st = dl_arc.lock().unwrap();
            st.downloaded_bytes = downloaded;
            st.speed_mib_s = 0.0;
            st.phase = "Verifying SHA-256...".to_string();
        }
        let mut hasher = Sha256::new();
        let mut f = File::open(&part_path).map_err(|e| e.to_string())?;
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err("Cancelled during SHA-256 verification.".into());
            }
            let n = f.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        let got = format!("{:x}", hasher.finalize());
        if !got.eq_ignore_ascii_case(expected_sha) {
            return Err(format!("SHA-256 mismatch! expected {expected_sha}, got {got}"));
        }
    }

    if final_path.exists() {
        fs::remove_file(&final_path).map_err(|e| e.to_string())?;
    }
    fs::rename(&part_path, &final_path).map_err(|e| format!("Rename failed: {e}"))?;
    Ok(final_path)
}

#[derive(Debug, Clone)]
pub struct LocalPack {
    pub name: String,
    pub path: PathBuf,
    pub size_bytes: u64,
    modified: Option<SystemTime>,
    pub meta: Result<BasaltPackMeta, String>,
}

pub fn list_local_basalt_files(models_dir: &Path, previous: &[LocalPack]) -> Result<Vec<LocalPack>, String> {
    let mut out = Vec::new();
    let entries = match fs::read_dir(models_dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(format!("Cannot scan {}: {e}", models_dir.display())),
    };
    for entry in entries {
        let entry = entry.map_err(|e| format!("Cannot list local models: {e}"))?;
        let path = entry.path();
        if path.extension().and_then(|x| x.to_str()) != Some("basalt") {
            continue;
        }
        let info = entry.metadata().map_err(|e| format!("Cannot inspect {}: {e}", path.display()))?;
        if !info.is_file() {
            continue;
        }
        let name = entry.file_name().into_string().map_err(|_| "Invalid local model filename.")?;
        let size_bytes = info.len();
        let modified = info.modified().ok();
        // The Models tab refreshes every five seconds. Re-read only changed packs.
        let cached = previous.iter().find(|old| {
            old.path == path && old.size_bytes == size_bytes && modified.is_some() && old.modified == modified
        });
        let meta = cached.map(|old| old.meta.clone()).unwrap_or_else(|| inspect_basalt_pack(&path));
        out.push(LocalPack { name, path, size_bytes, modified, meta });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_card_meta_with_array_base_model_and_string_gated() {
        let payload = r#"{
            "id": "org/demo-basalt",
            "downloads": 1234,
            "likes": 56,
            "lastModified": "2026-12-13T10:20:30.000Z",
            "gated": "auto",
            "tags": ["basalt", "moe"],
            "cardData": {
                "license": "apache-2.0",
                "base_model": ["Qwen/Qwen4-35B-A3B", "other/model"],
                "quantized_by": "tester"
            },
            "siblings": [
                { "rfilename": "readme.md" },
                { "rfilename": "demo.basalt" }
            ]
        }"#;
        let detail: HfRepoDetailRaw = serde_json::from_str(payload).expect("parse HF detail");
        let meta = extract_card_meta(&detail);
        assert_eq!(meta.license.as_deref(), Some("apache-2.0"));
        assert_eq!(meta.base_model.as_deref(), Some("Qwen/Qwen4-35B-A3B"));
        assert_eq!(meta.quantized_by.as_deref(), Some("tester"));
        assert!(meta.gated);
        assert_eq!(meta.last_modified.as_deref(), Some("2026-12-13"));
        assert_eq!(meta.readme_filename.as_deref(), Some("readme.md"));
        assert_eq!(hf_repo_url("org/demo-basalt"), "https://huggingface.co/org/demo-basalt");
    }
}
