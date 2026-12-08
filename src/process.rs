use chrono::Local;
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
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

#[derive(Debug, Clone, Default)]
pub struct GitInfo {
    pub is_repo: bool,
    pub remote_url: String,
    pub branch: String,
    pub commit: String,
    pub subject: String,
    pub behind: Option<usize>,
    pub dirty: bool,
    pub binary_version: String,
    pub cuda13_path: Option<String>,
    pub vs2022_vcvars: Option<String>,
    pub ninja_path: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ExternalBasaltInfo {
    pub pid: u32,
    pub mem_kib: u64,
    pub is_port_listener: bool,
    pub is_managed: bool,
    pub is_attached_tree: bool,
}

impl ExternalBasaltInfo {
    pub fn is_orphan(&self) -> bool {
        !self.is_managed && !self.is_attached_tree
    }
}

pub struct ProcessManager {
    pub managed_pid: Arc<AtomicU32>,
    pub managed_running: Arc<AtomicBool>,
    pub attached_pid: Arc<AtomicU32>,
    pub service_verified: Arc<AtomicBool>,
    pub detected_instances: Arc<Mutex<Vec<ExternalBasaltInfo>>>,
    pub local_logs: Arc<Mutex<VecDeque<String>>>,

    pub build_running: Arc<AtomicBool>,
    pub build_pid: Arc<AtomicU32>,
    pub build_logs: Arc<Mutex<VecDeque<String>>>,
    pub build_status: Arc<Mutex<String>>,

    pub git_info: Arc<Mutex<GitInfo>>,
}

impl Default for ProcessManager {
    fn default() -> Self {
        Self {
            managed_pid: Arc::new(AtomicU32::new(0)),
            managed_running: Arc::new(AtomicBool::new(false)),
            attached_pid: Arc::new(AtomicU32::new(0)),
            service_verified: Arc::new(AtomicBool::new(false)),
            detected_instances: Arc::new(Mutex::new(Vec::new())),
            local_logs: Arc::new(Mutex::new(VecDeque::with_capacity(800))),
            build_running: Arc::new(AtomicBool::new(false)),
            build_pid: Arc::new(AtomicU32::new(0)),
            build_logs: Arc::new(Mutex::new(VecDeque::with_capacity(1500))),
            build_status: Arc::new(Mutex::new("Idle".to_string())),
            git_info: Arc::new(Mutex::new(GitInfo::default())),
        }
    }
}

fn push_log(buf: &Arc<Mutex<VecDeque<String>>>, line: String, cap: usize) {
    let mut g = buf.lock().unwrap();
    if g.len() >= cap {
        g.pop_front();
    }
    g.push_back(line);
}

fn pipe_reader<R: std::io::Read + Send + 'static>(
    reader: R,
    buf: Arc<Mutex<VecDeque<String>>>,
    prefix: &'static str,
    cap: usize,
) {
    thread::spawn(move || {
        let br = BufReader::new(reader);
        for line in br.lines().map_while(Result::ok) {
            let ts = Local::now().format("%H:%M:%S");
            push_log(&buf, format!("[{ts}]{prefix} {line}"), cap);
        }
    });
}

fn kill_tree(pid: u32) {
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

/// Find PID listening on TCP port (used if user stops an externally-started Basalt server).
pub fn find_pid_on_port(port: u16) -> Option<u32> {
    #[cfg(windows)]
    {
        let mut cmd = Command::new("netstat");
        cmd.args(["-ano", "-p", "TCP"]);
        cmd.creation_flags(CREATE_NO_WINDOW);
        let out = cmd.output().ok()?;
        let txt = String::from_utf8_lossy(&out.stdout);
        let needle = format!(":{port}");
        for line in txt.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 5 && parts[3].eq_ignore_ascii_case("LISTENING") && parts[1].ends_with(&needle) {
                if let Ok(pid) = parts[4].parse::<u32>() {
                    if pid > 0 {
                        return Some(pid);
                    }
                }
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        let _ = port;
        None
    }
}

#[cfg(windows)]
#[repr(C)]
struct ProcessEntry32W {
    dw_size: u32,
    cnt_usage: u32,
    th32_process_id: u32,
    th32_default_heap_id: usize,
    th32_module_id: u32,
    cnt_threads: u32,
    th32_parent_process_id: u32,
    pc_pri_class_base: i32,
    dw_flags: u32,
    sz_exe_file: [u16; 260],
}

#[cfg(windows)]
#[repr(C)]
struct ProcessMemoryCounters {
    cb: u32,
    page_fault_count: u32,
    peak_working_set_size: usize,
    working_set_size: usize,
    quota_peak_paged_pool_usage: usize,
    quota_paged_pool_usage: usize,
    quota_peak_non_paged_pool_usage: usize,
    quota_non_paged_pool_usage: usize,
    pagefile_usage: usize,
    peak_pagefile_usage: usize,
}

#[cfg(windows)]
extern "system" {
    fn CreateToolhelp32Snapshot(dw_flags: u32, th32_process_id: u32) -> isize;
    fn Process32FirstW(h_snapshot: isize, lppe: *mut ProcessEntry32W) -> i32;
    fn Process32NextW(h_snapshot: isize, lppe: *mut ProcessEntry32W) -> i32;
    fn OpenProcess(dw_desired_access: u32, b_inherit_handle: i32, dw_process_id: u32) -> isize;
    fn CloseHandle(h_object: isize) -> i32;
    fn K32GetProcessMemoryInfo(h_process: isize, ppsmem_counters: *mut ProcessMemoryCounters, cb: u32) -> i32;
}

#[cfg(windows)]
fn process_mem_kib(pid: u32) -> u64 {
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h == 0 {
            return 0;
        }
        let mut pmc: ProcessMemoryCounters = std::mem::zeroed();
        pmc.cb = std::mem::size_of::<ProcessMemoryCounters>() as u32;
        let ok = K32GetProcessMemoryInfo(h, &mut pmc, pmc.cb);
        CloseHandle(h);
        if ok != 0 {
            (pmc.working_set_size / 1024) as u64
        } else {
            0
        }
    }
}

pub fn snapshot_os_processes() -> (HashMap<u32, u32>, Vec<(u32, u32, String)>) {
    let mut parents = HashMap::new();
    let mut entries = Vec::new();
    #[cfg(windows)]
    {
        const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
        const INVALID_HANDLE_VALUE: isize = -1;
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE || snap == 0 {
                return (parents, entries);
            }
            let mut pe: ProcessEntry32W = std::mem::zeroed();
            pe.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;
            if Process32FirstW(snap, &mut pe) != 0 {
                loop {
                    let end = pe.sz_exe_file.iter().position(|&c| c == 0).unwrap_or(pe.sz_exe_file.len());
                    let name = String::from_utf16_lossy(&pe.sz_exe_file[..end]);
                    parents.insert(pe.th32_process_id, pe.th32_parent_process_id);
                    entries.push((pe.th32_process_id, pe.th32_parent_process_id, name));
                    if Process32NextW(snap, &mut pe) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snap);
        }
    }
    (parents, entries)
}

pub fn is_descendant_of(pid: u32, root_pid: u32, parents: &HashMap<u32, u32>) -> bool {
    if root_pid == 0 || pid == 0 {
        return false;
    }
    let mut cur = pid;
    for _ in 0..16 {
        if cur == root_pid {
            return true;
        }
        match parents.get(&cur) {
            Some(&pp) if pp != 0 && pp != cur => cur = pp,
            _ => break,
        }
    }
    false
}

/// Discovers running `basalt.exe` processes via native Windows Toolhelp32 snapshot.
pub fn list_basalt_os_processes() -> Vec<(u32, u64)> {
    let (_parents, entries) = snapshot_os_processes();
    let mut res = Vec::new();
    for (pid, _ppid, img) in entries {
        if img.eq_ignore_ascii_case("basalt.exe") {
            #[cfg(windows)]
            let mem_kib = process_mem_kib(pid);
            #[cfg(not(windows))]
            let mem_kib = 0;
            res.push((pid, mem_kib));
        }
    }
    res
}

impl ProcessManager {
    /// Background scanner that discovers running/orphaned basalt.exe instances and auto-attaches on launch.
    /// Uses process-tree ancestry so child `python.exe` and GPU worker `basalt.exe` processes are recognized
    /// as part of the active Managed/Attached tree and NEVER flagged or killed as orphans.
    /// Only treats the port listener as Basalt when `service_verified` is true (`"service": "basalt"`).
    pub fn spawn_instance_scanner(&self, port_shared: Arc<Mutex<u16>>) {
        let managed_pid = self.managed_pid.clone();
        let attached_pid = self.attached_pid.clone();
        let service_verified = self.service_verified.clone();
        let detected = self.detected_instances.clone();
        let logs = self.local_logs.clone();

        thread::spawn(move || {
            let mut announced_attach: u32 = 0;
            loop {
                let port = *port_shared.lock().unwrap();
                let is_verified_basalt = service_verified.load(Ordering::SeqCst);
                let port_pid = if is_verified_basalt {
                    find_pid_on_port(port)
                } else {
                    None
                };
                let cur_managed = managed_pid.load(Ordering::SeqCst);
                let (parents, all_procs) = snapshot_os_processes();

                let mut instances: Vec<ExternalBasaltInfo> = Vec::new();
                for (pid, _ppid, img) in &all_procs {
                    if img.eq_ignore_ascii_case("basalt.exe") {
                        #[cfg(windows)]
                        let mem_kib = process_mem_kib(*pid);
                        #[cfg(not(windows))]
                        let mem_kib = 0;
                        instances.push(ExternalBasaltInfo {
                            pid: *pid,
                            mem_kib,
                            is_port_listener: port_pid == Some(*pid),
                            is_managed: is_descendant_of(*pid, cur_managed, &parents),
                            is_attached_tree: false,
                        });
                    }
                }

                if let Some(pp) = port_pid {
                    if !instances.iter().any(|i| i.pid == pp) {
                        #[cfg(windows)]
                        let mem_kib = process_mem_kib(pp);
                        #[cfg(not(windows))]
                        let mem_kib = 0;
                        instances.push(ExternalBasaltInfo {
                            pid: pp,
                            mem_kib,
                            is_port_listener: true,
                            is_managed: is_descendant_of(pp, cur_managed, &parents),
                            is_attached_tree: false,
                        });
                    }
                }

                // Auto-attach if we are not managing our own process and an external instance is running.
                if cur_managed == 0 {
                    let prev = attached_pid.load(Ordering::SeqCst);
                    let still_alive = prev != 0 && instances.iter().any(|i| i.pid == prev);
                    let active_attach = if still_alive {
                        prev
                    } else {
                        let candidate = instances
                            .iter()
                            .find(|i| i.is_port_listener)
                            .or_else(|| instances.iter().max_by_key(|i| i.mem_kib))
                            .map(|i| i.pid)
                            .unwrap_or(0);
                        attached_pid.store(candidate, Ordering::SeqCst);
                        if candidate != 0 && candidate != announced_attach {
                            announced_attach = candidate;
                            let ts = Local::now().format("%H:%M:%S");
                            push_log(
                                &logs,
                                format!("[{ts}] Auto-attached to existing Basalt instance (PID {candidate})."),
                                800,
                            );
                        } else if candidate == 0 {
                            announced_attach = 0;
                        }
                        candidate
                    };

                    // Walk up to the top-most Basalt ancestor (e.g., basalt.exe -> python.exe -> basalt.exe worker)
                    let mut attach_root = active_attach;
                    while let Some(&pp) = parents.get(&attach_root) {
                        if pp != 0 && pp != attach_root && instances.iter().any(|i| i.pid == pp) {
                            attach_root = pp;
                        } else {
                            break;
                        }
                    }
                    if attach_root != 0 {
                        for inst in &mut instances {
                            if is_descendant_of(inst.pid, attach_root, &parents) {
                                inst.is_attached_tree = true;
                            }
                        }
                    }
                } else {
                    attached_pid.store(0, Ordering::SeqCst);
                    announced_attach = 0;
                }

                *detected.lock().unwrap() = instances;
                thread::sleep(std::time::Duration::from_secs(2));
            }
        });
    }

    pub fn attach_to_pid(&self, pid: u32) {
        self.attached_pid.store(pid, Ordering::SeqCst);
        let ts = Local::now().format("%H:%M:%S");
        push_log(&self.local_logs, format!("[{ts}] Attached to Basalt process (PID {pid})."), 800);
    }

    pub fn kill_specific_pid(&self, pid: u32) {
        let ts = Local::now().format("%H:%M:%S");
        push_log(&self.local_logs, format!("[{ts}] Terminating Basalt process tree (PID {pid})..."), 800);
        kill_tree(pid);
        if self.managed_pid.load(Ordering::SeqCst) == pid {
            self.managed_pid.store(0, Ordering::SeqCst);
            self.managed_running.store(false, Ordering::SeqCst);
        }
        if self.attached_pid.load(Ordering::SeqCst) == pid {
            self.attached_pid.store(0, Ordering::SeqCst);
        }
    }

    pub fn kill_all_orphans(&self) {
        let pids: Vec<u32> = self
            .detected_instances
            .lock()
            .unwrap()
            .iter()
            .filter(|i| i.is_orphan())
            .map(|i| i.pid)
            .collect();
        let ts = Local::now().format("%H:%M:%S");
        if pids.is_empty() {
            push_log(&self.local_logs, format!("[{ts}] No orphaned Basalt processes detected."), 800);
            return;
        }
        push_log(&self.local_logs, format!("[{ts}] Cleaning up {} orphaned Basalt process(es): {:?}", pids.len(), pids), 800);
        for pid in pids {
            kill_tree(pid);
        }
    }

    pub fn start_basalt(&self, root: &Path, config_path: &Path, open_visible_console: bool) -> Result<(), String> {
        if self.managed_running.load(Ordering::SeqCst) {
            return Err("Basalt is already running (managed by this UI).".into());
        }
        let exe = root.join("bin").join(if cfg!(windows) { "basalt.exe" } else { "basalt" });
        if !exe.exists() {
            return Err(format!("Basalt binary not found at {}", exe.display()));
        }
        let py = root.join(".venv").join("Scripts").join("python.exe");

        // Ensure standard cache/profile dirs exist
        let _ = std::fs::create_dir_all(root.join("profiles"));
        let _ = std::fs::create_dir_all(root.join("cache"));

        let mut cmd = Command::new(&exe);
        cmd.current_dir(root)
            .arg("serve")
            .arg("--config")
            .arg(config_path);
        if py.exists() {
            cmd.arg("--python").arg(&py);
        }

        let ts = Local::now().format("%H:%M:%S");
        push_log(
            &self.local_logs,
            format!(
                "[{ts}] Starting Basalt ({}) -> {}",
                if open_visible_console { "visible console" } else { "integrated logs" },
                config_path.display()
            ),
            800,
        );

        let mut child: Child = if open_visible_console {
            #[cfg(windows)]
            {
                cmd.creation_flags(CREATE_NEW_CONSOLE);
            }
            cmd.spawn().map_err(|e| format!("Failed to launch Basalt: {e}"))?
        } else {
            #[cfg(windows)]
            {
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
            cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
            let mut c = cmd.spawn().map_err(|e| format!("Failed to launch Basalt: {e}"))?;
            if let Some(out) = c.stdout.take() {
                pipe_reader(out, self.local_logs.clone(), "", 800);
            }
            if let Some(err) = c.stderr.take() {
                pipe_reader(err, self.local_logs.clone(), " [err]", 800);
            }
            c
        };

        let pid = child.id();
        self.managed_pid.store(pid, Ordering::SeqCst);
        self.managed_running.store(true, Ordering::SeqCst);

        let managed_pid = self.managed_pid.clone();
        let managed_running = self.managed_running.clone();
        let logs = self.local_logs.clone();
        thread::spawn(move || {
            let status = child.wait();
            let ts = Local::now().format("%H:%M:%S");
            match status {
                Ok(s) => push_log(&logs, format!("[{ts}] Basalt exited (code: {:?})", s.code()), 800),
                Err(e) => push_log(&logs, format!("[{ts}] Basalt wait error: {e}"), 800),
            }
            managed_pid.store(0, Ordering::SeqCst);
            managed_running.store(false, Ordering::SeqCst);
        });

        Ok(())
    }

    pub fn stop_basalt(&self, port: u16) {
        let pid = self.managed_pid.swap(0, Ordering::SeqCst);
        let ts = Local::now().format("%H:%M:%S");
        if pid != 0 {
            push_log(&self.local_logs, format!("[{ts}] Stopping Basalt process tree (PID {pid})..."), 800);
            kill_tree(pid);
            self.managed_running.store(false, Ordering::SeqCst);
            return;
        }
        // Stop attached external instance + any remaining orphaned basalt.exe engines (never touch non-Basalt port listeners)
        let attached = self.attached_pid.swap(0, Ordering::SeqCst);
        let mut killed_any = false;
        if attached != 0 {
            push_log(&self.local_logs, format!("[{ts}] Stopping attached Basalt process tree (PID {attached})..."), 800);
            kill_tree(attached);
            killed_any = true;
        }
        let basalt_procs = list_basalt_os_processes();
        if self.service_verified.load(Ordering::SeqCst) {
            if let Some(ext_pid) = find_pid_on_port(port) {
                if ext_pid != attached {
                    push_log(
                        &self.local_logs,
                        format!("[{ts}] Stopping verified Basalt listener on port {port} (PID {ext_pid})..."),
                        800,
                    );
                    kill_tree(ext_pid);
                    killed_any = true;
                }
            }
        }
        for (orphan_pid, _) in basalt_procs {
            if orphan_pid != attached {
                push_log(&self.local_logs, format!("[{ts}] Cleaning up orphaned basalt.exe (PID {orphan_pid})..."), 800);
                kill_tree(orphan_pid);
                killed_any = true;
            }
        }
        if !killed_any {
            push_log(&self.local_logs, format!("[{ts}] No running Basalt process found."), 800);
        }
    }

    pub fn refresh_git_and_toolchain(&self, root: PathBuf, do_fetch: bool) {
        let info_arc = self.git_info.clone();
        let logs = self.build_logs.clone();
        let status = self.build_status.clone();
        thread::spawn(move || {
            if do_fetch {
                *status.lock().unwrap() = "Fetching origin...".to_string();
                let _ = run_cmd_capture(&root, "git", &["-c", "http.sslBackend=openssl", "fetch", "origin"]);
            }

            let mut gi = GitInfo::default();
            gi.is_repo = root.join(".git").exists();
            if gi.is_repo {
                gi.remote_url = run_cmd_capture(&root, "git", &["remote", "get-url", "origin"])
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                gi.branch = run_cmd_capture(&root, "git", &["rev-parse", "--abbrev-ref", "HEAD"])
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                gi.commit = run_cmd_capture(&root, "git", &["rev-parse", "--short", "HEAD"])
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                gi.subject = run_cmd_capture(&root, "git", &["log", "-1", "--pretty=%s"])
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                gi.dirty = !run_cmd_capture(&root, "git", &["status", "--porcelain"])
                    .unwrap_or_default()
                    .trim()
                    .is_empty();
                if let Some(cnt) = run_cmd_capture(&root, "git", &["rev-list", "--count", "HEAD..@{u}"]) {
                    gi.behind = cnt.trim().parse::<usize>().ok();
                }
            }

            let exe = root.join("bin").join(if cfg!(windows) { "basalt.exe" } else { "basalt" });
            if exe.exists() {
                gi.binary_version = run_cmd_capture(&root, &exe.to_string_lossy(), &["--version"])
                    .unwrap_or_default()
                    .trim()
                    .to_string();
            }

            gi.cuda13_path = detect_cuda13_root().map(|p| p.display().to_string());
            gi.vs2022_vcvars = detect_vcvars64().map(|p| p.display().to_string());
            gi.ninja_path = detect_ninja().map(|p| p.display().to_string());

            if do_fetch {
                let ts = Local::now().format("%H:%M:%S");
                push_log(
                    &logs,
                    format!(
                        "[{ts}] Git fetch complete: {} @ {} (behind: {})",
                        gi.branch,
                        gi.commit,
                        gi.behind.map(|n| n.to_string()).unwrap_or_else(|| "?".into())
                    ),
                    1500,
                );
                *status.lock().unwrap() = "Ready".to_string();
            }

            *info_arc.lock().unwrap() = gi;
        });
    }

    pub fn git_pull(&self, root: PathBuf) {
        if self.build_running.swap(true, Ordering::SeqCst) {
            return;
        }
        let running = self.build_running.clone();
        let pid_arc = self.build_pid.clone();
        let logs = self.build_logs.clone();
        let status = self.build_status.clone();
        let info_arc = self.git_info.clone();

        thread::spawn(move || {
            *status.lock().unwrap() = "Running git pull...".to_string();
            let ts = Local::now().format("%H:%M:%S");
            push_log(&logs, format!("[{ts}] === git pull --ff-only ==="), 1500);

            let res = spawn_and_stream(
                &root,
                "git",
                &["-c", "http.sslBackend=openssl", "pull", "--ff-only"],
                &pid_arc,
                &logs,
            );
            *status.lock().unwrap() = match res {
                Ok(0) => "Git pull succeeded".to_string(),
                Ok(c) => format!("Git pull exited with code {c}"),
                Err(e) => format!("Git pull failed: {e}"),
            };

            // Refresh git info
            let mut gi = info_arc.lock().unwrap().clone();
            if let Some(c) = run_cmd_capture(&root, "git", &["rev-parse", "--short", "HEAD"]) {
                gi.commit = c.trim().to_string();
            }
            if let Some(s) = run_cmd_capture(&root, "git", &["log", "-1", "--pretty=%s"]) {
                gi.subject = s.trim().to_string();
            }
            if let Some(b) = run_cmd_capture(&root, "git", &["rev-list", "--count", "HEAD..@{u}"]) {
                gi.behind = b.trim().parse::<usize>().ok();
            }
            *info_arc.lock().unwrap() = gi;

            pid_arc.store(0, Ordering::SeqCst);
            running.store(false, Ordering::SeqCst);
        });
    }

    pub fn set_remote_url(&self, root: PathBuf, new_url: String) {
        let info_arc = self.git_info.clone();
        let logs = self.build_logs.clone();
        let status = self.build_status.clone();
        thread::spawn(move || {
            let trimmed = new_url.trim().to_string();
            if trimmed.is_empty() {
                *status.lock().unwrap() = "Git URL cannot be empty".into();
                return;
            }
            let ts = Local::now().format("%H:%M:%S");
            let ok = run_cmd_capture(&root, "git", &["remote", "set-url", "origin", &trimmed]).is_some()
                || run_cmd_capture(&root, "git", &["remote", "add", "origin", &trimmed]).is_some();
            if ok {
                let _ = run_cmd_capture(&root, "git", &["config", "http.sslBackend", "openssl"]);
                let _ = run_cmd_capture(&root, "git", &["-c", "http.sslBackend=openssl", "fetch", "origin"]);
                push_log(&logs, format!("[{ts}] Updated origin -> {trimmed} and fetched."), 1500);
                let mut gi = info_arc.lock().unwrap().clone();
                gi.remote_url = trimmed;
                if let Some(b) = run_cmd_capture(&root, "git", &["rev-list", "--count", "HEAD..@{u}"]) {
                    gi.behind = b.trim().parse::<usize>().ok();
                }
                *info_arc.lock().unwrap() = gi;
                *status.lock().unwrap() = "Updated git origin".into();
            } else {
                push_log(&logs, format!("[{ts}] Failed to update git origin to {trimmed}"), 1500);
                *status.lock().unwrap() = "Failed to set origin".into();
            }
        });
    }

    pub fn clone_only(&self, root: PathBuf, repo_url: String, branch: String) {
        if self.build_running.swap(true, Ordering::SeqCst) {
            return;
        }
        let running = self.build_running.clone();
        let pid_arc = self.build_pid.clone();
        let logs = self.build_logs.clone();
        let status = self.build_status.clone();
        let info_arc = self.git_info.clone();

        thread::spawn(move || {
            let url = repo_url.trim().to_string();
            let br = branch.trim().to_string();
            let ts = Local::now().format("%H:%M:%S");
            if url.is_empty() {
                *status.lock().unwrap() = "Git repository URL is empty".into();
                running.store(false, Ordering::SeqCst);
                return;
            }
            if root.join(".git").exists() {
                push_log(&logs, format!("[{ts}] {} already contains a .git repository. Choose a new folder or use Git Pull / Switch Origin.", root.display()), 1500);
                *status.lock().unwrap() = "Destination is already a git repo".into();
                running.store(false, Ordering::SeqCst);
                return;
            }
            *status.lock().unwrap() = format!("Cloning {url}...");
            push_log(&logs, format!("[{ts}] === git clone {url} -> {} ===", root.display()), 1500);
            let parent = root.parent().unwrap_or_else(|| Path::new("."));
            let _ = std::fs::create_dir_all(parent);
            let root_str = root.to_string_lossy().to_string();
            let mut args: Vec<&str> = vec!["-c", "http.sslBackend=openssl", "clone"];
            if !br.is_empty() {
                args.push("--branch");
                args.push(&br);
            }
            args.push(&url);
            args.push(&root_str);

            match spawn_and_stream(parent, "git", &args, &pid_arc, &logs) {
                Ok(0) => {
                    let _ = run_cmd_capture(&root, "git", &["config", "http.sslBackend", "openssl"]);
                    push_log(&logs, format!("[{ts}] === Clone complete! ==="), 1500);
                    *status.lock().unwrap() = "Clone complete".into();
                    let mut gi = info_arc.lock().unwrap().clone();
                    gi.is_repo = true;
                    gi.remote_url = url;
                    gi.branch = run_cmd_capture(&root, "git", &["rev-parse", "--abbrev-ref", "HEAD"])
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    gi.commit = run_cmd_capture(&root, "git", &["rev-parse", "--short", "HEAD"])
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    gi.subject = run_cmd_capture(&root, "git", &["log", "-1", "--pretty=%s"])
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    gi.behind = Some(0);
                    *info_arc.lock().unwrap() = gi;
                }
                Ok(c) => {
                    push_log(&logs, format!("[{ts}] Clone exited with code {c}"), 1500);
                    *status.lock().unwrap() = format!("Clone failed (exit {c})");
                }
                Err(e) => {
                    push_log(&logs, format!("[{ts}] Clone error: {e}"), 1500);
                    *status.lock().unwrap() = format!("Clone error: {e}");
                }
            }
            pid_arc.store(0, Ordering::SeqCst);
            running.store(false, Ordering::SeqCst);
        });
    }

    pub fn clone_or_build(
        &self,
        root: PathBuf,
        repo_url: String,
        branch: String,
        models_arg: String,
        do_pull_first: bool,
    ) {
        if self.build_running.swap(true, Ordering::SeqCst) {
            return;
        }
        let running = self.build_running.clone();
        let pid_arc = self.build_pid.clone();
        let logs = self.build_logs.clone();
        let status = self.build_status.clone();
        let info_arc = self.git_info.clone();

        thread::spawn(move || {
            let ts = Local::now().format("%H:%M:%S");
            let url = if repo_url.trim().is_empty() {
                "https://github.com/jesdga95/basalt.git".to_string()
            } else {
                repo_url.trim().to_string()
            };
            let br = branch.trim().to_string();

            if !root.join(".git").exists() {
                *status.lock().unwrap() = format!("Cloning {url}...");
                push_log(&logs, format!("[{ts}] Cloning {url} into {}...", root.display()), 1500);
                let parent = root.parent().unwrap_or_else(|| Path::new("."));
                let _ = std::fs::create_dir_all(parent);
                let root_str = root.to_string_lossy().to_string();
                let mut args: Vec<&str> = vec!["-c", "http.sslBackend=openssl", "clone"];
                if !br.is_empty() {
                    args.push("--branch");
                    args.push(&br);
                }
                args.push(&url);
                args.push(&root_str);
                let clone_res = spawn_and_stream(parent, "git", &args, &pid_arc, &logs);
                if !matches!(clone_res, Ok(0)) {
                    *status.lock().unwrap() = "Clone failed (see build console)".to_string();
                    pid_arc.store(0, Ordering::SeqCst);
                    running.store(false, Ordering::SeqCst);
                    return;
                }
                let _ = run_cmd_capture(&root, "git", &["config", "http.sslBackend", "openssl"]);
            } else if do_pull_first {
                *status.lock().unwrap() = "Pulling latest source...".to_string();
                push_log(&logs, format!("[{ts}] === Step 1: git pull --ff-only ==="), 1500);
                let pull_res = spawn_and_stream(
                    &root,
                    "git",
                    &["-c", "http.sslBackend=openssl", "pull", "--ff-only"],
                    &pid_arc,
                    &logs,
                );
                if !matches!(pull_res, Ok(0)) {
                    *status.lock().unwrap() = "git pull failed".to_string();
                    pid_arc.store(0, Ordering::SeqCst);
                    running.store(false, Ordering::SeqCst);
                    return;
                }
            }

            let cuda13 = match detect_cuda13_root() {
                Some(p) => p,
                None => {
                    push_log(
                        &logs,
                        "ERROR: CUDA 13.x nvcc.exe not found under C:\\Program Files\\NVIDIA GPU Computing Toolkit\\CUDA\\v13.*".to_string(),
                        1500,
                    );
                    push_log(
                        &logs,
                        "Install CUDA 13.x Toolkit (compiler + headers) from https://developer.nvidia.com/cuda-downloads, then retry.".to_string(),
                        1500,
                    );
                    *status.lock().unwrap() = "Missing CUDA 13.x nvcc.exe".to_string();
                    pid_arc.store(0, Ordering::SeqCst);
                    running.store(false, Ordering::SeqCst);
                    return;
                }
            };

            let vcvars = match detect_vcvars64() {
                Some(p) => p,
                None => {
                    push_log(&logs, "ERROR: Visual Studio 2022 vcvars64.bat not found.".to_string(), 1500);
                    *status.lock().unwrap() = "Missing VS 2022 Build Tools".to_string();
                    pid_arc.store(0, Ordering::SeqCst);
                    running.store(false, Ordering::SeqCst);
                    return;
                }
            };

            let ninja_dir = detect_ninja()
                .and_then(|p| p.parent().map(|d| d.to_path_buf()));
            let cmake_dir = ninja_dir
                .as_ref()
                .and_then(|nd| nd.parent())
                .map(|p| p.join("CMake").join("bin"))
                .filter(|p| p.join("cmake.exe").exists());

            *status.lock().unwrap() = format!("Building Basalt ({models_arg})...");
            push_log(
                &logs,
                format!("=== Building Basalt (-DBASALT_MODELS={models_arg}) with {} ===", cuda13.display()),
                1500,
            );

            let mut extra_paths: Vec<String> = Vec::new();
            if let Some(cd) = &cmake_dir {
                extra_paths.push(cd.display().to_string());
            }
            if let Some(nd) = &ninja_dir {
                extra_paths.push(nd.display().to_string());
            }
            extra_paths.push(format!("{}\\bin", cuda13.display()));

            // Write a clean temporary .bat file to avoid Rust's cmd /C embedded-quote escaping (\"...)
            let bat_path = std::env::temp_dir().join(format!("basalt-ui-build-{}.bat", std::process::id()));
            let bat_body = format!(
                "@echo off\r\n\
                 setlocal\r\n\
                 call \"{}\" >nul\r\n\
                 if errorlevel 1 exit /b 1\r\n\
                 set \"PATH={};%PATH%\"\r\n\
                 set \"CUDA_PATH={}\"\r\n\
                 cmake -S . -B build -G Ninja -DCMAKE_BUILD_TYPE=Release \"-DBASALT_MODELS={}\" -DCUDAToolkit_ROOT=\"{}\" -DCMAKE_CUDA_COMPILER=\"{}\\bin\\nvcc.exe\"\r\n\
                 if errorlevel 1 exit /b 1\r\n\
                 cmake --build build\r\n\
                 exit /b %ERRORLEVEL%\r\n",
                vcvars.display(),
                extra_paths.join(";"),
                cuda13.display(),
                models_arg,
                cuda13.display(),
                cuda13.display()
            );
            if let Err(e) = std::fs::write(&bat_path, bat_body) {
                push_log(&logs, format!("ERROR: Failed to write temp build script: {e}"), 1500);
                *status.lock().unwrap() = format!("Temp script error: {e}");
                pid_arc.store(0, Ordering::SeqCst);
                running.store(false, Ordering::SeqCst);
                return;
            }

            let bat_str = bat_path.to_string_lossy().to_string();
            let build_res = spawn_and_stream(&root, "cmd", &["/D", "/C", "call", &bat_str], &pid_arc, &logs);
            let _ = std::fs::remove_file(&bat_path);
            match build_res {
                Ok(0) => {
                    // Copy CUDA 13 runtime DLLs beside bin\basalt.exe
                    for dll in ["cudart64_13.dll", "cublas64_13.dll", "cublasLt64_13.dll"] {
                        for sub in ["bin\\x64", "bin"] {
                            let src = cuda13.join(sub).join(dll);
                            if src.exists() {
                                let _ = std::fs::copy(&src, root.join("bin").join(dll));
                                break;
                            }
                        }
                    }
                    let ver = run_cmd_capture(&root, &root.join("bin").join("basalt.exe").to_string_lossy(), &["--version"])
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    push_log(&logs, format!("=== Build succeeded! basalt --version => {ver} ==="), 1500);
                    *status.lock().unwrap() = format!("Build succeeded ({ver})");
                    info_arc.lock().unwrap().binary_version = ver;
                }
                Ok(c) => {
                    push_log(&logs, format!("=== Build failed (exit code {c}) ==="), 1500);
                    *status.lock().unwrap() = format!("Build failed (exit {c})");
                }
                Err(e) => {
                    push_log(&logs, format!("=== Build launch error: {e} ==="), 1500);
                    *status.lock().unwrap() = format!("Build error: {e}");
                }
            }

            pid_arc.store(0, Ordering::SeqCst);
            running.store(false, Ordering::SeqCst);
        });
    }

    pub fn cancel_build(&self) {
        let pid = self.build_pid.swap(0, Ordering::SeqCst);
        if pid != 0 {
            kill_tree(pid);
            push_log(&self.build_logs, "=== Cancelled by user ===".to_string(), 1500);
            *self.build_status.lock().unwrap() = "Cancelled".to_string();
            self.build_running.store(false, Ordering::SeqCst);
        }
    }
}

fn run_cmd_capture(cwd: &Path, program: &str, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(program);
    cmd.current_dir(cwd).args(args);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output().ok()?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).to_string())
    } else {
        None
    }
}

fn spawn_and_stream(
    cwd: &Path,
    program: &str,
    args: &[&str],
    pid_arc: &Arc<AtomicU32>,
    logs: &Arc<Mutex<VecDeque<String>>>,
) -> Result<i32, String> {
    let mut cmd = Command::new(program);
    cmd.current_dir(cwd)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    pid_arc.store(child.id(), Ordering::SeqCst);

    if let Some(out) = child.stdout.take() {
        pipe_reader(out, logs.clone(), "", 1500);
    }
    if let Some(err) = child.stderr.take() {
        pipe_reader(err, logs.clone(), "", 1500);
    }
    let st = child.wait().map_err(|e| e.to_string())?;
    Ok(st.code().unwrap_or(-1))
}

pub fn detect_cuda13_root() -> Option<PathBuf> {
    let base = Path::new(r"C:\Program Files\NVIDIA GPU Computing Toolkit\CUDA");
    let entries = std::fs::read_dir(base).ok()?;
    let mut best: Option<PathBuf> = None;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("v13.") {
            let p = entry.path();
            if p.join("bin").join("nvcc.exe").exists() {
                if best.as_ref().map(|b| p > *b).unwrap_or(true) {
                    best = Some(p);
                }
            }
        }
    }
    best
}

pub fn detect_vcvars64() -> Option<PathBuf> {
    let candidates = [
        r"C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat",
        r"C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat",
        r"C:\Program Files\Microsoft Visual Studio\2022\Professional\VC\Auxiliary\Build\vcvars64.bat",
        r"C:\Program Files\Microsoft Visual Studio\2022\Enterprise\VC\Auxiliary\Build\vcvars64.bat",
    ];
    candidates.iter().map(PathBuf::from).find(|p| p.exists())
}

pub fn detect_ninja() -> Option<PathBuf> {
    let candidates = [
        r"C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\Ninja\ninja.exe",
        r"C:\Program Files\Microsoft Visual Studio\2022\Community\Common7\IDE\CommonExtensions\Microsoft\CMake\Ninja\ninja.exe",
        r"C:\Program Files\Microsoft Visual Studio\2022\Professional\Common7\IDE\CommonExtensions\Microsoft\CMake\Ninja\ninja.exe",
    ];
    candidates.iter().map(PathBuf::from).find(|p| p.exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_tree_descendant_prevents_false_orphans() {
        // basalt.exe (1000) -> python.exe (2000) -> basalt.exe worker (3000); stray orphan (9999)
        let mut parents = HashMap::new();
        parents.insert(1000, 500);
        parents.insert(2000, 1000);
        parents.insert(3000, 2000);
        parents.insert(9999, 123);

        assert!(is_descendant_of(1000, 1000, &parents));
        assert!(is_descendant_of(2000, 1000, &parents));
        assert!(is_descendant_of(3000, 1000, &parents));
        assert!(!is_descendant_of(9999, 1000, &parents));
        assert!(!is_descendant_of(3000, 0, &parents));
    }
}
