#![allow(dead_code)]
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::thread;
use std::time::{Duration, Instant};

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
    pub selected_repo: Arc<Mutex<Option<String>>>,
    pub repo_files: Arc<Mutex<Vec<HfBasaltFile>>>,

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
            selected_repo: Arc::new(Mutex::new(None)),
            repo_files: Arc::new(Mutex::new(Vec::new())),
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

    pub fn inspect_repo(&self, repo_id: String) {
        self.inspecting.store(true, Ordering::SeqCst);
        *self.selected_repo.lock().unwrap() = Some(repo_id.clone());
        let inspecting = self.inspecting.clone();
        let files_arc = self.repo_files.clone();
        let err_arc = self.search_error.clone();

        thread::spawn(move || {
            let client = reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(25))
                .user_agent(concat!("Basalt-UI/", env!("CARGO_PKG_VERSION")))
                .build();

            let url = format!("https://huggingface.co/api/models/{repo_id}?blobs=true");
            let res = client
                .map_err(|e| e.to_string())
                .and_then(|c| c.get(&url).send().map_err(|e| e.to_string()))
                .and_then(|r| {
                    if r.status().is_success() {
                        r.json::<HfRepoDetailRaw>().map_err(|e| e.to_string())
                    } else {
                        Err(format!("Repo inspect HTTP {}", r.status()))
                    }
                });

            match res {
                Ok(detail) => {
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
                    *files_arc.lock().unwrap() = basalt_files;
                }
                Err(e) => {
                    *err_arc.lock().unwrap() = Some(e);
                    files_arc.lock().unwrap().clear();
                }
            }
            inspecting.store(false, Ordering::SeqCst);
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
                    st.phase = "Complete & Verified".to_string();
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

pub fn list_local_basalt_files(models_dir: &Path) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(models_dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) == Some("basalt") {
                let name = e.file_name().to_string_lossy().to_string();
                let sz = e.metadata().map(|m| m.len()).unwrap_or(0);
                out.push((name, sz));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}
