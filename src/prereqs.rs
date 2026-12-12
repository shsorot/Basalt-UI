use crate::process::{detect_cuda13_root, detect_ninja, detect_vcvars64};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{
    atomic::{AtomicBool, Ordering},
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
pub enum PlatformOs {
    Windows,
    MacOs,
    Linux,
}

impl PlatformOs {
    pub fn current() -> Self {
        if cfg!(target_os = "windows") {
            PlatformOs::Windows
        } else if cfg!(target_os = "macos") {
            PlatformOs::MacOs
        } else {
            PlatformOs::Linux
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            PlatformOs::Windows => "Windows",
            PlatformOs::MacOs => "macOS",
            PlatformOs::Linux => "Linux",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageManager {
    Winget,
    Brew,
    Apt,
    Dnf,
    Pacman,
    Zypper,
    Apk,
    None,
}

impl PackageManager {
    pub fn label(&self) -> &'static str {
        match self {
            PackageManager::Winget => "winget",
            PackageManager::Brew => "brew (Homebrew)",
            PackageManager::Apt => "apt (Debian/Ubuntu)",
            PackageManager::Dnf => "dnf (Fedora/RHEL)",
            PackageManager::Pacman => "pacman (Arch)",
            PackageManager::Zypper => "zypper (openSUSE)",
            PackageManager::Apk => "apk (Alpine)",
            PackageManager::None => "none detected",
        }
    }

    pub fn short_name(&self) -> &'static str {
        match self {
            PackageManager::Winget => "winget",
            PackageManager::Brew => "brew",
            PackageManager::Apt => "apt",
            PackageManager::Dnf => "dnf",
            PackageManager::Pacman => "pacman",
            PackageManager::Zypper => "zypper",
            PackageManager::Apk => "apk",
            PackageManager::None => "manual",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrereqScope {
    Build,
    Convert,
}

impl PrereqScope {
    pub fn label(&self) -> &'static str {
        match self {
            PrereqScope::Build => "Source Build",
            PrereqScope::Convert => "Model Conversion",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrereqStatus {
    Ok,
    Missing,
    Outdated,
    OptionalMissing,
    NotApplicable,
}

#[derive(Debug, Clone)]
pub struct PrereqItem {
    pub id: &'static str,
    pub name: &'static str,
    pub scope: PrereqScope,
    pub status: PrereqStatus,
    pub detail: String,
    pub install_cmd: Option<String>,
    pub install_note: Option<String>,
    pub is_venv_setup: bool,
}

impl PrereqItem {
    pub fn needs_attention(&self) -> bool {
        matches!(self.status, PrereqStatus::Missing | PrereqStatus::Outdated)
    }
}

#[derive(Debug, Clone)]
pub struct PrereqReport {
    pub os: PlatformOs,
    pub pkg_mgr: PackageManager,
    pub pkg_mgr_detail: String,
    pub items: Vec<PrereqItem>,
    pub scanned: bool,
}

impl Default for PrereqReport {
    fn default() -> Self {
        Self {
            os: PlatformOs::current(),
            pkg_mgr: PackageManager::None,
            pkg_mgr_detail: String::new(),
            items: Vec::new(),
            scanned: false,
        }
    }
}

impl PrereqReport {
    pub fn missing_build(&self) -> Vec<&PrereqItem> {
        self.items
            .iter()
            .filter(|i| i.scope == PrereqScope::Build && i.needs_attention())
            .collect()
    }

    pub fn missing_convert(&self) -> Vec<&PrereqItem> {
        self.items
            .iter()
            .filter(|i| i.scope == PrereqScope::Convert && i.needs_attention())
            .collect()
    }

    pub fn total_missing_required(&self) -> usize {
        self.items.iter().filter(|i| i.needs_attention()).count()
    }

    pub fn build_ready(&self) -> bool {
        self.scanned && self.missing_build().is_empty()
    }

    pub fn convert_ready(&self) -> bool {
        self.scanned && self.missing_convert().is_empty()
    }

    /// Combines all missing package-manager install commands for a scope (or all scopes) into one shell command.
    pub fn combined_install_command(&self, scope: Option<PrereqScope>) -> Option<String> {
        let cmds: Vec<&str> = self
            .items
            .iter()
            .filter(|i| i.needs_attention() && scope.map(|s| i.scope == s).unwrap_or(true))
            .filter_map(|i| i.install_cmd.as_deref())
            .collect();
        if cmds.is_empty() {
            return None;
        }
        Some(cmds.join(" && "))
    }
}

pub struct PrereqManager {
    pub checking: Arc<AtomicBool>,
    pub report: Arc<Mutex<PrereqReport>>,
}

impl Default for PrereqManager {
    fn default() -> Self {
        Self {
            checking: Arc::new(AtomicBool::new(false)),
            report: Arc::new(Mutex::new(PrereqReport::default())),
        }
    }
}

impl PrereqManager {
    pub fn refresh(&self, basalt_root: PathBuf) {
        if self.checking.swap(true, Ordering::SeqCst) {
            return;
        }
        let checking = self.checking.clone();
        let report = self.report.clone();
        thread::spawn(move || {
            let res = check_all_prerequisites(&basalt_root);
            *report.lock().unwrap() = res;
            checking.store(false, Ordering::SeqCst);
        });
    }
}

/// Returns the platform-appropriate package manager install command for a logical tool ID.
pub fn install_command_for(tool_id: &str, os: PlatformOs, pm: PackageManager) -> Option<String> {
    match (os, pm) {
        (PlatformOs::Windows, PackageManager::Winget) => match tool_id {
            "git" => Some("winget install --id Git.Git -e --accept-source-agreements --accept-package-agreements".into()),
            "cmake" => Some("winget install --id Kitware.CMake -e --accept-source-agreements --accept-package-agreements".into()),
            "ninja" => Some("winget install --id Ninja-build.Ninja -e --accept-source-agreements --accept-package-agreements".into()),
            "compiler" => Some(
                "winget install --id Microsoft.VisualStudio.2022.BuildTools -e --accept-source-agreements --accept-package-agreements --override \"--passive --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended\"".into(),
            ),
            "cuda" => Some("winget install --id Nvidia.CUDA -e --accept-source-agreements --accept-package-agreements".into()),
            "python" => Some("winget install --id Python.Python.3.13 -e --accept-source-agreements --accept-package-agreements".into()),
            _ => None,
        },
        (PlatformOs::MacOs, PackageManager::Brew) => match tool_id {
            "git" => Some("brew install git".into()),
            "cmake" => Some("brew install cmake".into()),
            "ninja" => Some("brew install ninja".into()),
            "compiler" => Some("xcode-select --install".into()),
            "python" => Some("brew install python@3.13".into()),
            _ => None,
        },
        (PlatformOs::MacOs, PackageManager::None) => match tool_id {
            "compiler" => Some("xcode-select --install".into()),
            _ => None,
        },
        (PlatformOs::Linux, PackageManager::Apt) => match tool_id {
            "git" => Some("sudo apt-get update && sudo apt-get install -y git".into()),
            "cmake" => Some("sudo apt-get update && sudo apt-get install -y cmake".into()),
            "ninja" => Some("sudo apt-get update && sudo apt-get install -y ninja-build".into()),
            "compiler" => Some("sudo apt-get update && sudo apt-get install -y build-essential g++".into()),
            "cuda" => Some("sudo apt-get update && sudo apt-get install -y nvidia-cuda-toolkit".into()),
            "python" => Some("sudo apt-get update && sudo apt-get install -y python3 python3-venv python3-pip".into()),
            _ => None,
        },
        (PlatformOs::Linux, PackageManager::Dnf) => match tool_id {
            "git" => Some("sudo dnf install -y git".into()),
            "cmake" => Some("sudo dnf install -y cmake".into()),
            "ninja" => Some("sudo dnf install -y ninja-build".into()),
            "compiler" => Some("sudo dnf install -y gcc-c++ make".into()),
            "cuda" => Some("sudo dnf install -y cuda-toolkit".into()),
            "python" => Some("sudo dnf install -y python3 python3-pip".into()),
            _ => None,
        },
        (PlatformOs::Linux, PackageManager::Pacman) => match tool_id {
            "git" => Some("sudo pacman -S --needed git".into()),
            "cmake" => Some("sudo pacman -S --needed cmake".into()),
            "ninja" => Some("sudo pacman -S --needed ninja".into()),
            "compiler" => Some("sudo pacman -S --needed base-devel gcc".into()),
            "cuda" => Some("sudo pacman -S --needed cuda".into()),
            "python" => Some("sudo pacman -S --needed python python-pip".into()),
            _ => None,
        },
        (PlatformOs::Linux, PackageManager::Zypper) => match tool_id {
            "git" => Some("sudo zypper install -y git".into()),
            "cmake" => Some("sudo zypper install -y cmake".into()),
            "ninja" => Some("sudo zypper install -y ninja".into()),
            "compiler" => Some("sudo zypper install -y gcc-c++ make".into()),
            "cuda" => Some("sudo zypper install -y cuda-toolkit".into()),
            "python" => Some("sudo zypper install -y python313 python313-pip".into()),
            _ => None,
        },
        (PlatformOs::Linux, PackageManager::Apk) => match tool_id {
            "git" => Some("sudo apk add git".into()),
            "cmake" => Some("sudo apk add cmake".into()),
            "ninja" => Some("sudo apk add ninja".into()),
            "compiler" => Some("sudo apk add build-base g++".into()),
            "python" => Some("sudo apk add python3 py3-pip".into()),
            _ => None,
        },
        _ => None,
    }
}

fn capture_cmd_line(program: &str, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output().ok()?;
    let combined = if out.stdout.is_empty() {
        String::from_utf8_lossy(&out.stderr).to_string()
    } else {
        String::from_utf8_lossy(&out.stdout).to_string()
    };
    if out.status.success() {
        combined
            .lines()
            .find(|l| !l.trim().is_empty())
            .map(|l| l.trim().to_string())
    } else {
        None
    }
}

fn detect_package_manager(os: PlatformOs) -> (PackageManager, String) {
    match os {
        PlatformOs::Windows => {
            if let Some(ver) = capture_cmd_line("winget", &["--version"]) {
                (PackageManager::Winget, format!("winget {ver}"))
            } else {
                (
                    PackageManager::None,
                    "winget not found — install App Installer from Microsoft Store".into(),
                )
            }
        }
        PlatformOs::MacOs => {
            if let Some(ver) = capture_cmd_line("brew", &["--version"]) {
                (PackageManager::Brew, ver)
            } else {
                (
                    PackageManager::None,
                    "Homebrew not found — install from https://brew.sh".into(),
                )
            }
        }
        PlatformOs::Linux => {
            for (pm, bin) in [
                (PackageManager::Apt, "apt-get"),
                (PackageManager::Dnf, "dnf"),
                (PackageManager::Pacman, "pacman"),
                (PackageManager::Zypper, "zypper"),
                (PackageManager::Apk, "apk"),
            ] {
                if let Some(ver) = capture_cmd_line(bin, &["--version"]) {
                    return (pm, ver);
                }
            }
            (PackageManager::None, "No supported Linux package manager detected".into())
        }
    }
}

/// Parses the first `major.minor` version tuple from a `--version` output string.
pub fn parse_major_minor(text: &str) -> Option<(u32, u32)> {
    for tok in text.split(|c: char| !c.is_ascii_digit() && c != '.') {
        let mut parts = tok.split('.');
        if let (Some(a), Some(b)) = (parts.next(), parts.next()) {
            if !a.is_empty() && !b.is_empty() {
                if let (Ok(maj), Ok(min)) = (a.parse::<u32>(), b.parse::<u32>()) {
                    return Some((maj, min));
                }
            }
        }
    }
    None
}

/// Detects the best Python executable (Basalt `.venv` first, then system Python 3).
pub fn find_basalt_python(basalt_root: &Path) -> Option<(PathBuf, bool)> {
    let venv_py = if cfg!(windows) {
        basalt_root.join(".venv").join("Scripts").join("python.exe")
    } else {
        basalt_root.join(".venv").join("bin").join("python3")
    };
    if venv_py.is_file() {
        return Some((venv_py, true));
    }
    #[cfg(not(windows))]
    {
        let venv_py2 = basalt_root.join(".venv").join("bin").join("python");
        if venv_py2.is_file() {
            return Some((venv_py2, true));
        }
    }
    for bin in if cfg!(windows) {
        ["python", "python3"]
    } else {
        ["python3", "python"]
    } {
        if capture_cmd_line(bin, &["--version"]).is_some() {
            return Some((PathBuf::from(bin), false));
        }
    }
    None
}

pub fn venv_setup_command(basalt_root: &Path) -> String {
    let req = basalt_root.join("requirements.txt");
    if cfg!(windows) {
        let py_create = "python -m venv .venv";
        if req.is_file() {
            format!(
                "cd /d \"{}\" && {py_create} && .venv\\Scripts\\python.exe -m pip install --upgrade pip && .venv\\Scripts\\python.exe -m pip install -r requirements.txt",
                basalt_root.display()
            )
        } else {
            format!(
                "cd /d \"{}\" && {py_create} && .venv\\Scripts\\python.exe -m pip install numpy jinja2 pyyaml tqdm pillow pypdf psutil",
                basalt_root.display()
            )
        }
    } else if req.is_file() {
        format!(
            "cd \"{}\" && python3 -m venv .venv && .venv/bin/pip install --upgrade pip && .venv/bin/pip install -r requirements.txt",
            basalt_root.display()
        )
    } else {
        format!(
            "cd \"{}\" && python3 -m venv .venv && .venv/bin/pip install numpy jinja2 pyyaml tqdm pillow pypdf psutil",
            basalt_root.display()
        )
    }
}

pub fn check_all_prerequisites(basalt_root: &Path) -> PrereqReport {
    let os = PlatformOs::current();
    let (pkg_mgr, pkg_mgr_detail) = detect_package_manager(os);
    let mut items = Vec::new();

    // ---------------- Source Build prerequisites ----------------
    // 1. Git
    let git_ver = capture_cmd_line("git", &["--version"]);
    items.push(PrereqItem {
        id: "git",
        name: "Git",
        scope: PrereqScope::Build,
        status: if git_ver.is_some() { PrereqStatus::Ok } else { PrereqStatus::Missing },
        detail: git_ver.unwrap_or_else(|| "Not found on PATH".into()),
        install_cmd: install_command_for("git", os, pkg_mgr),
        install_note: None,
        is_venv_setup: false,
    });

    // 2. CMake 3.24+
    let cmake_ver = capture_cmd_line("cmake", &["--version"]);
    let (cmake_status, cmake_detail) = match cmake_ver {
        Some(v) => {
            if let Some((maj, min)) = parse_major_minor(&v) {
                if maj > 3 || (maj == 3 && min >= 24) {
                    (PrereqStatus::Ok, v)
                } else {
                    (PrereqStatus::Outdated, format!("{v} (need CMake 3.24+)"))
                }
            } else {
                (PrereqStatus::Ok, v)
            }
        }
        None => (PrereqStatus::Missing, "Not found on PATH (need 3.24+)".into()),
    };
    items.push(PrereqItem {
        id: "cmake",
        name: "CMake 3.24+",
        scope: PrereqScope::Build,
        status: cmake_status,
        detail: cmake_detail,
        install_cmd: install_command_for("cmake", os, pkg_mgr),
        install_note: None,
        is_venv_setup: false,
    });

    // 3. Ninja
    let ninja_path = detect_ninja();
    let ninja_ver = ninja_path
        .as_ref()
        .and_then(|p| capture_cmd_line(&p.to_string_lossy(), &["--version"]))
        .or_else(|| capture_cmd_line("ninja", &["--version"]));
    let (ninja_status, ninja_detail) = match (&ninja_path, ninja_ver) {
        (Some(p), Some(v)) => (PrereqStatus::Ok, format!("ninja {v} ({})", p.display())),
        (None, Some(v)) => (PrereqStatus::Ok, format!("ninja {v}")),
        (Some(p), None) => (PrereqStatus::Ok, p.display().to_string()),
        (None, None) => (PrereqStatus::Missing, "Not found (recommended fast CMake generator)".into()),
    };
    items.push(PrereqItem {
        id: "ninja",
        name: "Ninja",
        scope: PrereqScope::Build,
        status: ninja_status,
        detail: ninja_detail,
        install_cmd: install_command_for("ninja", os, pkg_mgr),
        install_note: None,
        is_venv_setup: false,
    });

    // 4. C++ Compiler (MSVC VS 2022 on Windows, GCC 13+ on Linux, Xcode CLT on macOS)
    let (comp_name, comp_status, comp_detail, comp_note) = match os {
        PlatformOs::Windows => match detect_vcvars64() {
            Some(p) => (
                "VS 2022 C++ Build Tools",
                PrereqStatus::Ok,
                p.display().to_string(),
                None,
            ),
            None => (
                "VS 2022 C++ Build Tools",
                PrereqStatus::Missing,
                "vcvars64.bat not found (MSVC 19.44+ required for CUDA 13)".into(),
                Some("Installs Visual Studio 2022 Build Tools with Desktop C++ workload.".into()),
            ),
        },
        PlatformOs::MacOs => match capture_cmd_line("clang++", &["--version"]) {
            Some(v) => ("Xcode Command Line Tools", PrereqStatus::Ok, v, None),
            None => (
                "Xcode Command Line Tools",
                PrereqStatus::Missing,
                "clang++ not found".into(),
                None,
            ),
        },
        PlatformOs::Linux => match capture_cmd_line("g++", &["--version"]) {
            Some(v) => {
                if let Some((maj, _)) = parse_major_minor(&v) {
                    if maj >= 13 {
                        ("GCC / g++ 13+", PrereqStatus::Ok, v, None)
                    } else {
                        ("GCC / g++ 13+", PrereqStatus::Outdated, format!("{v} (Basalt requires GCC 13+)"), None)
                    }
                } else {
                    ("GCC / g++ 13+", PrereqStatus::Ok, v, None)
                }
            }
            None => ("GCC / g++ 13+", PrereqStatus::Missing, "g++ not found on PATH".into(), None),
        },
    };
    items.push(PrereqItem {
        id: "compiler",
        name: comp_name,
        scope: PrereqScope::Build,
        status: comp_status,
        detail: comp_detail,
        install_cmd: install_command_for("compiler", os, pkg_mgr),
        install_note: comp_note,
        is_venv_setup: false,
    });

    // 5. CUDA 13.x Toolkit
    let (cuda_status, cuda_detail, cuda_note) = match os {
        PlatformOs::MacOs => (
            PrereqStatus::NotApplicable,
            "CUDA is not available on macOS (NVIDIA Blackwell GPU required for Basalt CUDA engine)".into(),
            None,
        ),
        PlatformOs::Windows | PlatformOs::Linux => {
            if let Some(root) = detect_cuda13_root() {
                let nvcc_bin = root.join("bin").join(if cfg!(windows) { "nvcc.exe" } else { "nvcc" });
                let ver = capture_cmd_line(&nvcc_bin.to_string_lossy(), &["--version"])
                    .unwrap_or_else(|| root.display().to_string());
                (PrereqStatus::Ok, format!("{} ({ver})", root.display()), None)
            } else if let Some(ver) = capture_cmd_line("nvcc", &["--version"]) {
                (PrereqStatus::Ok, ver, None)
            } else {
                (
                    PrereqStatus::Missing,
                    "CUDA 13.x Toolkit (nvcc) not found".into(),
                    Some("Required to compile Basalt CUDA kernels for Blackwell (sm_120/sm_121).".into()),
                )
            }
        }
    };
    items.push(PrereqItem {
        id: "cuda",
        name: "CUDA 13.x Toolkit (nvcc)",
        scope: PrereqScope::Build,
        status: cuda_status,
        detail: cuda_detail,
        install_cmd: if os == PlatformOs::MacOs {
            None
        } else {
            install_command_for("cuda", os, pkg_mgr)
        },
        install_note: cuda_note,
        is_venv_setup: false,
    });

    // ---------------- Model Conversion & Runtime prerequisites ----------------
    // 6. Python 3.12+
    let py_found = find_basalt_python(basalt_root);
    let (py_status, py_detail, active_py_path) = match py_found {
        Some((p, is_venv)) => {
            let ver = capture_cmd_line(&p.to_string_lossy(), &["--version"]).unwrap_or_default();
            let ok_ver = parse_major_minor(&ver)
                .map(|(maj, min)| maj > 3 || (maj == 3 && min >= 12))
                .unwrap_or(true);
            let tag = if is_venv { ".venv" } else { "system" };
            if ok_ver {
                (PrereqStatus::Ok, format!("{ver} ({tag}: {})", p.display()), Some(p))
            } else {
                (
                    PrereqStatus::Outdated,
                    format!("{ver} (Basalt requires Python 3.12+)"),
                    Some(p),
                )
            }
        }
        None => (PrereqStatus::Missing, "Python 3.12+ not found".into(), None),
    };
    items.push(PrereqItem {
        id: "python",
        name: "Python 3.12+",
        scope: PrereqScope::Convert,
        status: py_status,
        detail: py_detail,
        install_cmd: install_command_for("python", os, pkg_mgr),
        install_note: None,
        is_venv_setup: false,
    });

    // 7. Basalt Python .venv + numpy (and requirements.txt packages)
    let venv_dir = basalt_root.join(".venv");
    let (venv_status, venv_detail, has_torch_cuda) = if let Some(ref py) = active_py_path {
        let probe = capture_cmd_line(
            &py.to_string_lossy(),
            &[
                "-c",
                "import importlib, importlib.util; \
                 np = importlib.import_module('numpy').__version__ if importlib.util.find_spec('numpy') else ''; \
                 miss = [m for m in ('numpy','jinja2','yaml','PIL','pypdf') if not importlib.util.find_spec(m)]; \
                 tc = False; \
                 \n\
                 try:\n import torch; tc = bool(torch.cuda.is_available())\nexcept Exception:\n pass\n\
                 print(f'np={np}|miss={\",\".join(miss)}|tc={int(tc)}')",
            ],
        );
        if let Some(line) = probe {
            let mut np_ver = "";
            let mut miss = "";
            let mut tc = false;
            for part in line.split('|') {
                if let Some(v) = part.strip_prefix("np=") {
                    np_ver = v;
                } else if let Some(v) = part.strip_prefix("miss=") {
                    miss = v;
                } else if let Some(v) = part.strip_prefix("tc=") {
                    tc = v == "1";
                }
            }
            if !np_ver.is_empty() && miss.is_empty() && venv_dir.is_dir() {
                (
                    PrereqStatus::Ok,
                    format!(".venv ready · numpy {np_ver} + all requirements.txt packages"),
                    tc,
                )
            } else if !np_ver.is_empty() && venv_dir.is_dir() {
                (
                    PrereqStatus::Outdated,
                    format!(".venv has numpy {np_ver}, missing server pkg(s): {miss}"),
                    tc,
                )
            } else if !np_ver.is_empty() {
                (
                    PrereqStatus::Ok,
                    format!("numpy {np_ver} available (system Python; .venv recommended)"),
                    tc,
                )
            } else {
                (
                    PrereqStatus::Missing,
                    "numpy / requirements.txt not installed in Basalt .venv".into(),
                    tc,
                )
            }
        } else {
            (
                PrereqStatus::Missing,
                "Could not query Python packages (run .venv setup)".into(),
                false,
            )
        }
    } else {
        (
            PrereqStatus::Missing,
            "Requires Python 3.12+ first".into(),
            false,
        )
    };
    items.push(PrereqItem {
        id: "venv_numpy",
        name: "Python .venv & numpy (convert.py)",
        scope: PrereqScope::Convert,
        status: venv_status,
        detail: venv_detail,
        install_cmd: Some(venv_setup_command(basalt_root)),
        install_note: Some("Creates <Basalt>\\.venv and installs requirements.txt (numpy, jinja2, pyyaml, pillow, pypdf).".into()),
        is_venv_setup: true,
    });

    // 8. tools/convert/convert.py present
    let conv_script = basalt_root.join("tools").join("convert").join("convert.py");
    items.push(PrereqItem {
        id: "convert_script",
        name: "Basalt Converter (tools/convert/convert.py)",
        scope: PrereqScope::Convert,
        status: if conv_script.is_file() {
            PrereqStatus::Ok
        } else {
            PrereqStatus::Missing
        },
        detail: if conv_script.is_file() {
            conv_script.display().to_string()
        } else {
            format!("Not found at {} — clone or point Basalt Folder to a Basalt checkout", conv_script.display())
        },
        install_cmd: None,
        install_note: None,
        is_venv_setup: false,
    });

    // 9. Optional PyTorch CUDA for --expert-device cuda acceleration
    let torch_cmd = if cfg!(windows) {
        format!(
            "cd /d \"{}\" && .venv\\Scripts\\python.exe -m pip install torch --index-url https://download.pytorch.org/whl/cu128",
            basalt_root.display()
        )
    } else {
        format!(
            "cd \"{}\" && .venv/bin/pip install torch --index-url https://download.pytorch.org/whl/cu128",
            basalt_root.display()
        )
    };
    items.push(PrereqItem {
        id: "torch_cuda",
        name: "PyTorch CUDA (Optional · GPU expert quant)",
        scope: PrereqScope::Convert,
        status: if has_torch_cuda {
            PrereqStatus::Ok
        } else {
            PrereqStatus::OptionalMissing
        },
        detail: if has_torch_cuda {
            "torch + CUDA available (--expert-device cuda enabled)".into()
        } else {
            "Not installed — CPU conversion works out of the box; install only to speed up Qwen4 BF16 expert quantization".into()
        },
        install_cmd: Some(torch_cmd),
        install_note: Some("Optional (~2.5 GB download). CPU conversion only requires numpy.".into()),
        is_venv_setup: true,
    });

    PrereqReport {
        os,
        pkg_mgr,
        pkg_mgr_detail,
        items,
        scanned: true,
    }
}

/// Launches a prerequisite installation command in a **visible user-controlled console window**
/// so the user can observe progress, approve UAC/sudo prompts, and retain full control.
pub fn launch_install_in_visible_console(command: &str, title: &str) -> Result<(), String> {
    if command.trim().is_empty() {
        return Err("No install command available for this item.".into());
    }

    #[cfg(windows)]
    {
        let mut cmd = Command::new("cmd.exe");
        let full = format!("title {title} && {command} & echo. & echo === Done (close window or press any key) ===");
        cmd.args(["/K", &full]);
        cmd.creation_flags(CREATE_NEW_CONSOLE);
        cmd.spawn()
            .map_err(|e| format!("Failed to open console window: {e}"))?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        let escaped = command.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!("tell application \"Terminal\" to do script \"{escaped}\"");
        Command::new("osascript")
            .args(["-e", &script])
            .spawn()
            .map_err(|e| format!("Failed to open Terminal.app: {e}"))?;
        Ok(())
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = title;
        let wrapped = format!("{command}; echo; read -p 'Press Enter to close...' _");
        for (term, args) in [
            ("x-terminal-emulator", vec!["-e", "bash", "-lc", &wrapped]),
            ("gnome-terminal", vec!["--", "bash", "-lc", &wrapped]),
            ("konsole", vec!["-e", "bash", "-lc", &wrapped]),
            ("xfce4-terminal", vec!["-e", &format!("bash -lc \"{}\"", wrapped.replace('"', "\\\""))]),
            ("xterm", vec!["-e", "bash", "-lc", &wrapped]),
        ] {
            if Command::new(term).args(&args).spawn().is_ok() {
                return Ok(());
            }
        }
        Err("No terminal emulator found on PATH — copy the command and run it in your shell.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tool_versions_reliably() {
        assert_eq!(parse_major_minor("cmake version 4.4.4"), Some((4, 4)));
        assert_eq!(parse_major_minor("Python 3.13.17"), Some((3, 13)));
        assert_eq!(parse_major_minor("g++ (Ubuntu 13.3.0-6ubuntu2) 13.3.0"), Some((13, 3)));
        assert_eq!(parse_major_minor("no version here"), None);
    }

    #[test]
    fn generates_correct_commands_per_os_and_package_manager() {
        let win_git = install_command_for("git", PlatformOs::Windows, PackageManager::Winget).unwrap();
        assert!(win_git.starts_with("winget install --id Git.Git"));

        let win_cuda = install_command_for("cuda", PlatformOs::Windows, PackageManager::Winget).unwrap();
        assert!(win_cuda.contains("Nvidia.CUDA"));

        let mac_cmake = install_command_for("cmake", PlatformOs::MacOs, PackageManager::Brew).unwrap();
        assert_eq!(mac_cmake, "brew install cmake");

        let mac_comp = install_command_for("compiler", PlatformOs::MacOs, PackageManager::Brew).unwrap();
        assert_eq!(mac_comp, "xcode-select --install");

        let apt_ninja = install_command_for("ninja", PlatformOs::Linux, PackageManager::Apt).unwrap();
        assert!(apt_ninja.contains("apt-get install -y ninja-build"));

        let dnf_ninja = install_command_for("ninja", PlatformOs::Linux, PackageManager::Dnf).unwrap();
        assert!(dnf_ninja.contains("dnf install -y ninja-build"));

        let arch_py = install_command_for("python", PlatformOs::Linux, PackageManager::Pacman).unwrap();
        assert!(arch_py.contains("pacman -S --needed python"));
    }

    #[test]
    fn live_prerequisite_check_when_basalt_present() {
        let root = Path::new(r"F:\Basalt");
        if !root.exists() {
            return;
        }
        let rep = check_all_prerequisites(root);
        assert!(rep.scanned);
        assert_eq!(rep.os, PlatformOs::Windows);
        assert_eq!(rep.pkg_mgr, PackageManager::Winget);
        assert!(rep.convert_ready(), "expected convert ready on live machine: {:?}", rep.missing_convert());
        assert!(rep.build_ready(), "expected build ready on live machine: {:?}", rep.missing_build());
    }
}
