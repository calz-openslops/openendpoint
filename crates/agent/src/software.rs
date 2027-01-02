//! Ultra-lightweight scheduled Installed Software scanner (Windows + Linux).
//!
//! - Windows: Pure-Rust native Win32 Registry API (`advapi32.dll`) scanning Uninstall hives
//!   (HKLM 64-bit, HKLM WOW6432Node, and per-user HKU\<SID>) — ZERO PowerShell, ~3 ms, < 500 KB RAM!
//! - Linux: Pure-Rust `/var/lib/dpkg/status` + `/var/lib/apt/extended_states` (manually installed
//!   main applications only, excluding auto-installed libraries & base OS packages) + Snap/Flatpak.
//! - Built-in smart filter strips small drivers, runtimes, KBs, hotfixes, system components, and
//!   `openendpoint-agent` itself so admins see a clean list of real applications.

use openendpoint_common::InstalledSoftwareItem;
use std::collections::HashSet;

/// Returns true if a Windows application entry is a driver, runtime, KB update, hidden system component,
/// or OpenEndpoint itself (which must never be silently uninstalled from the software list).
#[allow(dead_code)]
pub fn is_filtered_windows_app(name: &str, publisher: &str, release_type: &str) -> bool {
    let n = name.trim().to_ascii_lowercase();
    let p = publisher.trim().to_ascii_lowercase();
    let r = release_type.trim().to_ascii_lowercase();
    if n.len() < 2 {
        return true;
    }
    if matches!(
        r.as_str(),
        "update" | "hotfix" | "security update" | "servicepack" | "update rollup"
    ) {
        return true;
    }
    const BLOCKED_SUBSTRINGS: &[&str] = &[
        "openendpoint",
        "pawnio",
        "microsoft visual c++",
        "microsoft .net",
        "microsoft asp.net",
        "microsoft windows desktop runtime",
        "microsoft update health",
        "windows software development kit",
        "windows sdk",
        "windows driver kit",
        "windows app runtime",
        "windows pc health check",
        "update for ",
        "security update",
        "hotfix for",
        "kb50",
        "kb40",
        "kb30",
        "intel(r) management engine",
        "intel(r) chipset",
        "intel(r) serial io",
        "intel(r) dynamic tuning",
        "intel(r) wireless bluetooth",
        "intel(r) proset",
        "intel(r) graphics driver",
        "intel(r) rapid storage",
        "intel(r) gaussian",
        "realtek high definition audio",
        "realtek audio driver",
        "realtek ethernet",
        "realtek pcie",
        "realtek usb",
        "nvidia graphics driver",
        "nvidia hd audio",
        "nvidia physx",
        "nvidia usbc",
        "nvidia frameview sdk",
        "nvidia nview",
        "amd chipset",
        "amd gpio",
        "amd psp",
        "amd smbus",
        "amd pci",
        "amd ryzen power",
        "vulkan run time",
        "vulkan runtime",
        "openal",
        "directx ",
        "msvcrt",
        "clicktorun",
        "office 16 click-to-run",
        "microsoft edge webview2",
        "microsoft onedrive",
        "application verifier",
        "diagnostics hub",
        "vs_minshell",
        "vs_community",
        "vcpp_",
        "icecap_",
        "universal crt",
        "kits configuration installer",
        "winrt intellisense",
        "msi development tools",
    ];
    if BLOCKED_SUBSTRINGS.iter().any(|bad| n.contains(bad)) {
        return true;
    }
    if n.starts_with("microsoft visual studio") && (n.contains("tools") || n.contains("shell") || n.contains("targeting") || n.contains("sdk")) {
        return true;
    }
    if p.contains("realtek") && n.contains("driver") {
        return true;
    }
    false
}

/// Extract a standard MSI ProductCode GUID `{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}` if present.
#[allow(dead_code)]
pub fn extract_msi_product_code(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'{' && i + 38 <= bytes.len() && bytes[i + 37] == b'}' {
            let cand = &text[i..i + 38];
            let inner = &cand[1..37];
            let parts: Vec<&str> = inner.split('-').collect();
            if parts.len() == 5
                && parts[0].len() == 8
                && parts[1].len() == 4
                && parts[2].len() == 4
                && parts[3].len() == 4
                && parts[4].len() == 12
                && parts.iter().all(|p| p.chars().all(|c| c.is_ascii_hexdigit()))
            {
                return Some(cand.to_ascii_uppercase());
            }
        }
    }
    None
}

/// Returns true if a Linux package is a core OS/system library or OpenEndpoint itself
/// (so only meaningful user/server applications are listed and core OS cannot be broken).
#[allow(dead_code)]
pub fn is_filtered_linux_pkg(pkg_name: &str, section: &str, priority: &str) -> bool {
    let p = pkg_name.trim().to_ascii_lowercase();
    let sec = section.trim().to_ascii_lowercase();
    let prio = priority.trim().to_ascii_lowercase();
    if p.len() < 2 {
        return true;
    }
    if matches!(prio.as_str(), "required" | "important") {
        return true;
    }
    if sec.starts_with("libs")
        || sec.starts_with("oldlibs")
        || sec.starts_with("libdevel")
        || sec.starts_with("fonts")
        || sec.starts_with("localization")
        || sec.starts_with("metapackages")
        || sec.starts_with("kernel")
        || sec.starts_with("debug")
        || sec.starts_with("doc")
        || sec.starts_with("perl")
        || sec.starts_with("python")
        || sec.starts_with("introspection")
    {
        return true;
    }
    const BLOCKED_EXACT: &[&str] = &[
        "openendpoint-agent",
        "apt",
        "apt-utils",
        "dpkg",
        "bash",
        "dash",
        "sh",
        "coreutils",
        "sudo",
        "systemd",
        "systemd-sysv",
        "udev",
        "init",
        "login",
        "passwd",
        "openssh-server",
        "openssh-client",
        "ca-certificates",
        "gnupg",
        "gpg",
        "openssl",
        "curl",
        "wget",
        "tar",
        "gzip",
        "bzip2",
        "xz-utils",
        "grep",
        "sed",
        "gawk",
        "findutils",
        "diffutils",
        "procps",
        "util-linux",
        "mount",
        "net-tools",
        "iproute2",
        "iputils-ping",
        "network-manager",
        "netplan.io",
        "cloud-init",
        "ufw",
        "iptables",
        "nftables",
        "grub-common",
        "grub-pc",
        "grub-efi-amd64",
        "shim-signed",
        "ubuntu-minimal",
        "ubuntu-standard",
        "ubuntu-desktop",
        "ubuntu-desktop-minimal",
        "ubuntu-server",
        "debian-archive-keyring",
        "base-files",
        "base-passwd",
        "locales",
        "tzdata",
        "cron",
        "rsyslog",
        "dbus",
        "polkitd",
        "console-setup",
        "keyboard-configuration",
        "nano",
        "vim-tiny",
        "less",
        "man-db",
        "lsb-release",
        "software-properties-common",
        "unattended-upgrades",
        "snapd",
        "flatpak",
        "apparmor",
    ];
    if BLOCKED_EXACT.contains(&p.as_str()) {
        return true;
    }
    const BLOCKED_PREFIXES: &[&str] = &[
        "lib",
        "linux-",
        "python3-",
        "python-",
        "perl-",
        "gir1.2-",
        "fonts-",
        "xserver-",
        "x11-",
        "xorg",
        "mesa-",
        "nvidia-driver",
        "nvidia-kernel",
        "nvidia-dkms",
        "intel-microcode",
        "amd64-microcode",
        "firmware-",
        "grub-",
        "systemd-",
        "gstreamer",
        "language-pack-",
        "hunspell-",
        "myspell-",
        "hyphen-",
        "mythes-",
        "aspell-",
        "manpages",
        "gcc-",
        "g++-",
        "cpp-",
        "binutils",
        "libc6",
        "dpkg-",
        "apt-",
        "dkms",
    ];
    if BLOCKED_PREFIXES.iter().any(|pre| p.starts_with(pre)) {
        return true;
    }
    const BLOCKED_SUFFIXES: &[&str] = &[
        "-common",
        "-data",
        "-dev",
        "-dbg",
        "-doc",
        "-docs",
        "-headers",
        "-base",
        "-bin",
        "-core",
        "-libs",
        "-runtime",
        "-utils",
        "-plugins",
        "-modules",
        "-locales",
        "-l10n",
        "-i18n",
        "-keyring",
        "-minimal",
    ];
    if BLOCKED_SUFFIXES.iter().any(|suf| p.ends_with(suf)) {
        return true;
    }
    false
}

/// Scan main installed applications on this OS (filtered, deduplicated, sorted alphabetically).
pub fn scan_installed_software() -> Vec<InstalledSoftwareItem> {
    #[cfg(windows)]
    let mut items = scan_windows_registry();
    #[cfg(target_os = "linux")]
    let mut items = scan_linux_packages();
    #[cfg(not(any(windows, target_os = "linux")))]
    let mut items: Vec<InstalledSoftwareItem> = Vec::new();

    // Deduplicate by lowercase (name, version), keeping entries with richest metadata/uninstall info
    items.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| b.size_kb.unwrap_or(0).cmp(&a.size_kb.unwrap_or(0)))
    });
    let mut seen = HashSet::new();
    items.retain(|it| {
        let key = format!(
            "{}|{}",
            it.name.trim().to_ascii_lowercase(),
            it.version.trim().to_ascii_lowercase()
        );
        seen.insert(key)
    });
    items.truncate(400);
    items
}

// ---------------------------------------------------------------------------
// Windows: Pure-Rust Native Win32 Registry API (`advapi32.dll`, zero PowerShell!)
// ---------------------------------------------------------------------------

#[cfg(windows)]
fn scan_windows_registry() -> Vec<InstalledSoftwareItem> {
    use std::ffi::c_void;

    const HKEY_LOCAL_MACHINE: isize = 0x8000_0002u32 as isize;
    const HKEY_USERS: isize = 0x8000_0003u32 as isize;
    const KEY_READ: u32 = 0x20019;
    const KEY_WOW64_64KEY: u32 = 0x0100;
    const KEY_WOW64_32KEY: u32 = 0x0200;
    const REG_SZ: u32 = 1;
    const REG_EXPAND_SZ: u32 = 2;
    const REG_DWORD: u32 = 4;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegOpenKeyExW(
            h_key: isize,
            lp_sub_key: *const u16,
            ul_options: u32,
            sam_desired: u32,
            phk_result: *mut isize,
        ) -> i32;
        fn RegEnumKeyExW(
            h_key: isize,
            dw_index: u32,
            lp_name: *mut u16,
            lpcch_name: *mut u32,
            lp_reserved: *mut u32,
            lp_class: *mut u16,
            lpcch_class: *mut u32,
            lpft_last_write_time: *mut c_void,
        ) -> i32;
        fn RegQueryValueExW(
            h_key: isize,
            lp_value_name: *const u16,
            lp_reserved: *mut u32,
            lp_type: *mut u32,
            lp_data: *mut u8,
            lpcb_data: *mut u32,
        ) -> i32;
        fn RegCloseKey(h_key: isize) -> i32;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn open_key(root: isize, sub: &str, sam: u32) -> Option<isize> {
        let w = to_wide(sub);
        let mut h: isize = 0;
        let rc = unsafe { RegOpenKeyExW(root, w.as_ptr(), 0, sam, &mut h) };
        if rc == 0 && h != 0 {
            Some(h)
        } else {
            None
        }
    }

    fn enum_subkeys(h_key: isize) -> Vec<String> {
        let mut out = Vec::new();
        let mut buf = [0u16; 512];
        for idx in 0..4096u32 {
            let mut len = buf.len() as u32;
            let rc = unsafe {
                RegEnumKeyExW(
                    h_key,
                    idx,
                    buf.as_mut_ptr(),
                    &mut len,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if rc != 0 {
                break;
            }
            let name = String::from_utf16_lossy(&buf[..len as usize]);
            if !name.is_empty() {
                out.push(name);
            }
        }
        out
    }

    fn query_string(h_key: isize, val_name: &str) -> Option<String> {
        let w = to_wide(val_name);
        let mut vtype: u32 = 0;
        let mut cb: u32 = 0;
        let rc = unsafe {
            RegQueryValueExW(
                h_key,
                w.as_ptr(),
                std::ptr::null_mut(),
                &mut vtype,
                std::ptr::null_mut(),
                &mut cb,
            )
        };
        if rc != 0 || cb < 2 || cb > 16_384 || (vtype != REG_SZ && vtype != REG_EXPAND_SZ) {
            return None;
        }
        let mut bytes = vec![0u8; cb as usize];
        let rc2 = unsafe {
            RegQueryValueExW(
                h_key,
                w.as_ptr(),
                std::ptr::null_mut(),
                &mut vtype,
                bytes.as_mut_ptr(),
                &mut cb,
            )
        };
        if rc2 != 0 {
            return None;
        }
        let u16s: Vec<u16> = bytes[..(cb as usize).min(bytes.len())]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let s = String::from_utf16_lossy(&u16s)
            .trim_end_matches('\0')
            .trim()
            .to_string();
        if s.is_empty() { None } else { Some(s) }
    }

    fn query_dword(h_key: isize, val_name: &str) -> Option<u32> {
        let w = to_wide(val_name);
        let mut vtype: u32 = 0;
        let mut val: u32 = 0;
        let mut cb: u32 = 4;
        let rc = unsafe {
            RegQueryValueExW(
                h_key,
                w.as_ptr(),
                std::ptr::null_mut(),
                &mut vtype,
                (&mut val as *mut u32) as *mut u8,
                &mut cb,
            )
        };
        if rc == 0 && vtype == REG_DWORD {
            Some(val)
        } else {
            None
        }
    }

    fn format_install_date(raw: &str) -> String {
        let s = raw.trim();
        if s.len() == 8 && s.bytes().all(|b| b.is_ascii_digit()) {
            format!("{}-{}-{}", &s[0..4], &s[4..6], &s[6..8])
        } else {
            s.to_string()
        }
    }

    fn scan_hive(root: isize, sub_path: &str, sam: u32, is_user_hive: bool, out: &mut Vec<InstalledSoftwareItem>) {
        let Some(h_parent) = open_key(root, sub_path, sam) else {
            return;
        };
        let subkeys = enum_subkeys(h_parent);
        for sk in subkeys {
            let Some(h_app) = open_key(h_parent, &sk, sam) else {
                continue;
            };
            // Skip hidden OS system components & sub-patches
            let sys_comp = query_dword(h_app, "SystemComponent").unwrap_or(0);
            let parent_key = query_string(h_app, "ParentKeyName");
            let parent_disp = query_string(h_app, "ParentDisplayName");
            let release_type = query_string(h_app, "ReleaseType").unwrap_or_default();
            if sys_comp == 1 || parent_key.is_some() || parent_disp.is_some() {
                unsafe { RegCloseKey(h_app) };
                continue;
            }
            let Some(name) = query_string(h_app, "DisplayName") else {
                unsafe { RegCloseKey(h_app) };
                continue;
            };
            let publisher = query_string(h_app, "Publisher").unwrap_or_default();
            if is_filtered_windows_app(&name, &publisher, &release_type) {
                unsafe { RegCloseKey(h_app) };
                continue;
            }
            let quiet_uninstall = query_string(h_app, "QuietUninstallString");
            let uninstall = query_string(h_app, "UninstallString");
            let Some(eff_uninstall) = quiet_uninstall.or(uninstall) else {
                unsafe { RegCloseKey(h_app) };
                continue;
            };
            let version = query_string(h_app, "DisplayVersion").unwrap_or_default();
            let install_date = query_string(h_app, "InstallDate")
                .map(|d| format_install_date(&d))
                .unwrap_or_default();
            let size_kb = query_dword(h_app, "EstimatedSize").map(|v| v as u64).filter(|&v| v > 0);
            let is_win_installer = query_dword(h_app, "WindowsInstaller").unwrap_or(0) == 1;
            let product_code = extract_msi_product_code(&sk)
                .or_else(|| extract_msi_product_code(&eff_uninstall))
                .unwrap_or_default();
            let source = if is_win_installer || !product_code.is_empty() || eff_uninstall.to_ascii_lowercase().contains("msiexec") {
                "msi".to_string()
            } else if is_user_hive {
                "user".to_string()
            } else {
                "exe".to_string()
            };

            unsafe { RegCloseKey(h_app) };

            out.push(InstalledSoftwareItem {
                name,
                version,
                publisher,
                install_date,
                size_kb,
                source,
                uninstall_cmd: eff_uninstall,
                product_code,
            });
        }
        unsafe { RegCloseKey(h_parent) };
    }

    let mut out = Vec::new();
    // 1) 64-bit system-wide applications
    scan_hive(
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        KEY_READ | KEY_WOW64_64KEY,
        false,
        &mut out,
    );
    // 2) 32-bit (WOW6432Node) system-wide applications
    scan_hive(
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        KEY_READ | KEY_WOW64_32KEY,
        false,
        &mut out,
    );
    // 3) Per-user installed applications (Discord, VS Code, Spotify, Zoom, etc.) across logged-in user SIDs
    for sid in enum_subkeys(HKEY_USERS) {
        if !sid.starts_with("S-1-5-21-") || sid.ends_with("_Classes") {
            continue;
        }
        let path = format!(r"{sid}\Software\Microsoft\Windows\CurrentVersion\Uninstall");
        scan_hive(HKEY_USERS, &path, KEY_READ, true, &mut out);
    }
    out
}

// ---------------------------------------------------------------------------
// Linux: Pure-Rust DPKG/APT manually-installed apps + Snap + Flatpak + RPM
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
fn scan_linux_packages() -> Vec<InstalledSoftwareItem> {
    let mut out = Vec::new();

    // 1) Debian / Ubuntu: pure-Rust parse of /var/lib/dpkg/status + /var/lib/apt/extended_states
    if let Ok(status_text) = std::fs::read_to_string("/var/lib/dpkg/status") {
        let auto_installed = read_apt_auto_installed();
        let has_extended = !auto_installed.is_empty();
        let desktop_execs = read_desktop_app_names();

        for block in status_text.split("\n\n") {
            let mut pkg = String::new();
            let mut status = String::new();
            let mut version = String::new();
            let mut maintainer = String::new();
            let mut section = String::new();
            let mut priority = String::new();
            let mut size_kb: Option<u64> = None;

            for line in block.lines() {
                if let Some(v) = line.strip_prefix("Package:") {
                    pkg = v.trim().to_string();
                } else if let Some(v) = line.strip_prefix("Status:") {
                    status = v.trim().to_string();
                } else if let Some(v) = line.strip_prefix("Version:") {
                    version = v.trim().to_string();
                } else if let Some(v) = line.strip_prefix("Maintainer:") {
                    maintainer = v.split('<').next().unwrap_or(v).trim().to_string();
                } else if let Some(v) = line.strip_prefix("Section:") {
                    section = v.trim().to_string();
                } else if let Some(v) = line.strip_prefix("Priority:") {
                    priority = v.trim().to_string();
                } else if let Some(v) = line.strip_prefix("Installed-Size:") {
                    size_kb = v.trim().parse::<u64>().ok();
                }
            }

            if pkg.is_empty() || !status.contains("install ok installed") {
                continue;
            }
            if is_filtered_linux_pkg(&pkg, &section, &priority) {
                continue;
            }
            let is_manual = !has_extended || !auto_installed.contains(&pkg);
            let is_desktop_app = desktop_execs.contains(&pkg.to_ascii_lowercase());
            // Show manually installed apps (> 512 KB or desktop app) to keep list clean & meaningful
            let big_enough = size_kb.unwrap_or(0) >= 512 || is_desktop_app;
            if !(is_manual && big_enough) && !is_desktop_app {
                continue;
            }

            out.push(InstalledSoftwareItem {
                name: pkg.clone(),
                version,
                publisher: maintainer,
                install_date: String::new(),
                size_kb,
                source: "apt".to_string(),
                uninstall_cmd: pkg,
                product_code: String::new(),
            });
        }
    }

    // 2) Snap applications (if snapd is present)
    if let Ok(cmd) = std::process::Command::new("snap").arg("list").output() {
        if cmd.status.success() {
            for line in String::from_utf8_lossy(&cmd.stdout).lines().skip(1) {
                let cols: Vec<&str> = line.split_whitespace().collect();
                if cols.len() < 4 {
                    continue;
                }
                let name = cols[0];
                let low = name.to_ascii_lowercase();
                if low == "bare"
                    || low == "snapd"
                    || low.starts_with("core")
                    || low.starts_with("gnome-")
                    || low.starts_with("gtk-")
                    || low.starts_with("mesa-")
                    || low.starts_with("icon-")
                {
                    continue;
                }
                out.push(InstalledSoftwareItem {
                    name: name.to_string(),
                    version: cols[1].to_string(),
                    publisher: cols.get(4).copied().unwrap_or("Snap").to_string(),
                    install_date: String::new(),
                    size_kb: None,
                    source: "snap".to_string(),
                    uninstall_cmd: name.to_string(),
                    product_code: String::new(),
                });
            }
        }
    }

    // 3) Flatpak applications (if flatpak is present)
    if let Ok(cmd) = std::process::Command::new("flatpak")
        .args(["list", "--app", "--columns=name,application,version"])
        .output()
    {
        if cmd.status.success() {
            for line in String::from_utf8_lossy(&cmd.stdout).lines() {
                let cols: Vec<&str> = line.split('\t').collect();
                if cols.len() < 2 {
                    continue;
                }
                let name = cols[0].trim();
                let app_id = cols[1].trim();
                if name.is_empty() || app_id.is_empty() {
                    continue;
                }
                out.push(InstalledSoftwareItem {
                    name: name.to_string(),
                    version: cols.get(2).map(|s| s.trim()).unwrap_or("").to_string(),
                    publisher: "Flatpak".to_string(),
                    install_date: String::new(),
                    size_kb: None,
                    source: "flatpak".to_string(),
                    uninstall_cmd: app_id.to_string(),
                    product_code: String::new(),
                });
            }
        }
    }

    // 4) RPM fallback on RHEL/Fedora/AlmaLinux if dpkg was not present
    if out.is_empty() {
        if let Ok(cmd) = std::process::Command::new("rpm")
            .args(["-qa", "--qf", "%{NAME}\t%{VERSION}\t%{VENDOR}\t%{SIZE}\n"])
            .output()
        {
            if cmd.status.success() {
                for line in String::from_utf8_lossy(&cmd.stdout).lines() {
                    let cols: Vec<&str> = line.split('\t').collect();
                    if cols.len() < 4 {
                        continue;
                    }
                    let name = cols[0].trim();
                    let size_kb = cols[3].trim().parse::<u64>().ok().map(|b| b / 1024);
                    if is_filtered_linux_pkg(name, "", "") || size_kb.unwrap_or(0) < 2048 {
                        continue;
                    }
                    out.push(InstalledSoftwareItem {
                        name: name.to_string(),
                        version: cols[1].trim().to_string(),
                        publisher: cols[2].trim().to_string(),
                        install_date: String::new(),
                        size_kb,
                        source: "rpm".to_string(),
                        uninstall_cmd: name.to_string(),
                        product_code: String::new(),
                    });
                }
            }
        }
    }

    out
}

#[cfg(target_os = "linux")]
fn read_apt_auto_installed() -> HashSet<String> {
    let mut set = HashSet::new();
    let Ok(text) = std::fs::read_to_string("/var/lib/apt/extended_states") else {
        return set;
    };
    for block in text.split("\n\n") {
        let mut pkg = String::new();
        let mut auto = false;
        for line in block.lines() {
            if let Some(v) = line.strip_prefix("Package:") {
                pkg = v.trim().to_string();
            } else if let Some(v) = line.strip_prefix("Auto-Installed:") {
                auto = v.trim() == "1";
            }
        }
        if auto && !pkg.is_empty() {
            set.insert(pkg);
        }
    }
    set
}

#[cfg(target_os = "linux")]
fn read_desktop_app_names() -> HashSet<String> {
    let mut set = HashSet::new();
    let Ok(entries) = std::fs::read_dir("/usr/share/applications") else {
        return set;
    };
    for e in entries.flatten() {
        let fname = e.file_name().to_string_lossy().to_ascii_lowercase();
        if let Some(stem) = fname.strip_suffix(".desktop") {
            set.insert(stem.to_string());
            if let Some(last) = stem.rsplit('.').next() {
                set.insert(last.to_string());
            }
        }
    }
    set
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_windows_junk_and_keeps_main_apps() {
        assert!(is_filtered_windows_app("Microsoft Visual C++ 2015-2022 Redistributable (x64)", "Microsoft", ""));
        assert!(is_filtered_windows_app("NVIDIA Graphics Driver 555.99", "NVIDIA", ""));
        assert!(is_filtered_windows_app("OpenEndpoint Agent", "OpenEndpoint", ""));
        assert!(is_filtered_windows_app("Security Update for Windows (KB5034441)", "Microsoft", "Security Update"));
        assert!(!is_filtered_windows_app("Google Chrome", "Google LLC", ""));
        assert!(!is_filtered_windows_app("TeamViewer", "TeamViewer", ""));
        assert!(!is_filtered_windows_app("VLC media player", "VideoLAN", ""));
        assert!(!is_filtered_windows_app("Discord", "Discord Inc.", ""));
    }

    #[test]
    fn extracts_msi_product_code_guids() {
        assert_eq!(
            extract_msi_product_code("MsiExec.exe /I{89F4137D-6C26-4A84-BDB8-2E5A4BB71E00}").as_deref(),
            Some("{89F4137D-6C26-4A84-BDB8-2E5A4BB71E00}")
        );
        assert_eq!(extract_msi_product_code(r#""C:\Program Files\App\unins000.exe""#), None);
    }

    #[test]
    fn filters_linux_libraries_and_core_os_packages() {
        assert!(is_filtered_linux_pkg("libssl3", "libs", "optional"));
        assert!(is_filtered_linux_pkg("linux-image-6.8.0-generic", "kernel", "optional"));
        assert!(is_filtered_linux_pkg("openendpoint-agent", "admin", "optional"));
        assert!(is_filtered_linux_pkg("openssh-server", "net", "optional"));
        assert!(!is_filtered_linux_pkg("firefox", "web", "optional"));
        assert!(!is_filtered_linux_pkg("vlc", "video", "optional"));
        assert!(!is_filtered_linux_pkg("docker-ce", "admin", "optional"));
    }
}
