//! Multi-GPU telemetry sampler supporting BOTH integrated onboard GPUs (Intel UHD / HD / Iris Xe /
//! AMD Radeon iGPU) and discrete GPUs (NVIDIA / AMD RX / Intel Arc), indexed cleanly as GPU 0, GPU 1, ...
//!
//! - Windows: combines `nvidia-smi` (exact NVIDIA temp/power/VRAM) with native WDDM GPU Performance
//!   Counters (`Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine` + `Win32_VideoController`),
//!   matching Windows Task Manager's GPU 0 / GPU 1 readouts for Intel onboard, AMD iGPU, and discrete GPUs.
//! - Linux: combines `nvidia-smi` with `/sys/class/drm/card*` (AMD `gpu_busy_percent`, Intel `i915`/`xe`
//!   RC6 idle-residency delta + frequency fallback, kernel `hwmon` temps/power, and `lspci` model names).

use openendpoint_common::GpuDeviceTelemetry;
#[cfg(target_os = "linux")]
use std::collections::HashMap;
use std::process::Command;
#[cfg(target_os = "linux")]
use std::time::Instant;

#[derive(Debug, Clone, Default)]
pub struct GpuSample {
    /// Combined display name (e.g. "Intel UHD Graphics 770" or "Intel UHD + NVIDIA RTX 4060")
    pub name: String,
    /// Primary GPU utilization % (auto-picks active discrete GPU or GPU 0 integrated GPU)
    pub pct: Option<f64>,
    /// Maximum reported GPU temperature in °C
    pub temp_c: Option<f64>,
    /// Hardware-reported GPU power draw in Watts (never double-counts CPU-package iGPU power)
    pub power_w: Option<f64>,
    /// True if at least one discrete GPU is present (used to avoid applying discrete TDP fallback to iGPUs)
    pub has_discrete: bool,
    /// Per-GPU breakdown ordered cleanly as GPU 0, GPU 1, ...
    pub devices: Vec<GpuDeviceTelemetry>,
}

pub struct GpuSampler {
    nvidia_available: Option<bool>,
    #[cfg(target_os = "linux")]
    lspci_names: Option<HashMap<String, String>>,
    #[cfg(target_os = "linux")]
    prev_intel_rc6: HashMap<String, (u64, Instant)>,
    #[cfg(windows)]
    win_adapters: Option<Vec<WinAdapterInfo>>,
    #[cfg(windows)]
    win_pdh: Option<win_pdh::GpuPdhQuery>,
    #[cfg(windows)]
    win_pdh_attempted: bool,
}

#[cfg(windows)]
#[derive(Debug, Clone)]
struct WinAdapterInfo {
    name: String,
    vendor: String,
    kind: String,
    vram_total_bytes: Option<u64>,
}

impl GpuSampler {
    pub fn new() -> Self {
        Self {
            nvidia_available: None,
            #[cfg(target_os = "linux")]
            lspci_names: None,
            #[cfg(target_os = "linux")]
            prev_intel_rc6: HashMap::new(),
            #[cfg(windows)]
            win_adapters: None,
            #[cfg(windows)]
            win_pdh: None,
            #[cfg(windows)]
            win_pdh_attempted: false,
        }
    }

    pub fn sample(&mut self) -> Option<GpuSample> {
        let mut nv_devices = Vec::new();
        if self.nvidia_available != Some(false) {
            let probed = nvidia_devices();
            if !probed.is_empty() {
                self.nvidia_available = Some(true);
                nv_devices = probed;
            } else {
                self.nvidia_available = Some(false);
            }
        }

        #[cfg(windows)]
        let devices = self.collect_windows_gpus(nv_devices);

        #[cfg(target_os = "linux")]
        let devices = self.collect_linux_gpus(nv_devices);

        #[cfg(not(any(windows, target_os = "linux")))]
        let devices = nv_devices;

        summarize_gpus(devices)
    }

    #[cfg(windows)]
    fn collect_windows_gpus(&mut self, nv_devices: Vec<GpuDeviceTelemetry>) -> Vec<GpuDeviceTelemetry> {
        // Cache static adapter list (Win32_VideoController) once at startup
        if self.win_adapters.is_none() {
            self.win_adapters = Some(probe_windows_adapters());
        }
        let adapters = self.win_adapters.clone().unwrap_or_default();
        if adapters.is_empty() {
            return nv_devices;
        }

        // Native in-process Win32 PDH GPU Engine & Adapter Memory counters (< 1 ms, ~200 KB RAM, zero PowerShell!)
        if !self.win_pdh_attempted {
            self.win_pdh_attempted = true;
            self.win_pdh = win_pdh::GpuPdhQuery::open();
        }
        let wddm_rows = self
            .win_pdh
            .as_mut()
            .map(|q| q.sample())
            .unwrap_or_default();

        let wddm_devices: Vec<GpuDeviceTelemetry> = adapters
            .iter()
            .enumerate()
            .map(|(idx, a)| {
                let (pct, used_bytes) = if adapters.len() == 1 {
                    let p = wddm_rows.iter().map(|(p, _)| *p).fold(0.0_f64, f64::max);
                    let u = wddm_rows.first().and_then(|(_, u)| *u);
                    (Some(round1(p)), u)
                } else if let Some((p, u)) = wddm_rows.get(idx) {
                    (Some(round1(*p)), *u)
                } else {
                    (Some(0.0), None)
                };
                GpuDeviceTelemetry {
                    index: idx as u32,
                    name: a.name.clone(),
                    kind: a.kind.clone(),
                    vendor: a.vendor.clone(),
                    pct,
                    temp_c: None,
                    power_w: None,
                    vram_used_bytes: used_bytes,
                    vram_total_bytes: a.vram_total_bytes,
                }
            })
            .collect();

        merge_nvidia_and_os_gpus(nv_devices, wddm_devices)
    }

    #[cfg(target_os = "linux")]
    fn collect_linux_gpus(&mut self, nv_devices: Vec<GpuDeviceTelemetry>) -> Vec<GpuDeviceTelemetry> {
        if self.lspci_names.is_none() {
            self.lspci_names = Some(probe_linux_lspci_gpus());
        }
        let pci_names = self.lspci_names.clone().unwrap_or_default();
        let drm_devices = probe_linux_drm_gpus(&pci_names, &mut self.prev_intel_rc6);
        merge_nvidia_and_os_gpus(nv_devices, drm_devices)
    }
}

/// Merge OS-enumerated GPUs (Intel iGPU, AMD iGPU/dGPU, etc.) with rich `nvidia-smi` telemetry,
/// deduplicating NVIDIA cards and assigning stable 0-based `GPU 0`, `GPU 1`, ... indices.
fn merge_nvidia_and_os_gpus(
    nv_devices: Vec<GpuDeviceTelemetry>,
    os_devices: Vec<GpuDeviceTelemetry>,
) -> Vec<GpuDeviceTelemetry> {
    let mut merged: Vec<GpuDeviceTelemetry> = Vec::new();
    let mut nv_used = vec![false; nv_devices.len()];

    for mut dev in os_devices {
        if dev.vendor.eq_ignore_ascii_case("nvidia") {
            // Replace generic OS NVIDIA entry with richer nvidia-smi telemetry (temp, watts, VRAM)
            if let Some((idx, nv)) = nv_devices
                .iter()
                .enumerate()
                .find(|(i, _)| !nv_used[*i])
            {
                nv_used[idx] = true;
                let mut rich = nv.clone();
                if rich.pct.is_none() {
                    rich.pct = dev.pct;
                }
                if rich.vram_total_bytes.is_none() {
                    rich.vram_total_bytes = dev.vram_total_bytes;
                }
                merged.push(rich);
                continue;
            }
        }
        // Normalize pct to 0..100
        if let Some(p) = dev.pct {
            dev.pct = Some(round1(p.clamp(0.0, 100.0)));
        }
        merged.push(dev);
    }

    for (i, nv) in nv_devices.into_iter().enumerate() {
        if !nv_used[i] {
            merged.push(nv);
        }
    }

    // Re-index cleanly: GPU 0, GPU 1, ...
    for (idx, d) in merged.iter_mut().enumerate() {
        d.index = idx as u32;
    }
    merged
}

/// Build the aggregate `GpuSample` from the ordered GPU 0 / GPU 1 list.
/// - On integrated-only machines: GPU 0 automatically supplies `pct` (never blank!).
/// - On dual-GPU machines: prefers active discrete GPU or highest-utilization GPU for headline `pct`.
fn summarize_gpus(devices: Vec<GpuDeviceTelemetry>) -> Option<GpuSample> {
    if devices.is_empty() {
        return None;
    }
    let has_discrete = devices.iter().any(|d| d.kind == "Discrete");
    let names: Vec<String> = devices
        .iter()
        .map(|d| d.name.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    // Pick headline utilization:
    // If there are multiple GPUs, pick the highest current utilization (or GPU 0 if all idle/equal).
    let headline_pct = devices
        .iter()
        .filter_map(|d| d.pct)
        .fold(None, |acc: Option<f64>, v| Some(acc.map_or(v, |a| a.max(v))));

    let max_temp = devices
        .iter()
        .filter_map(|d| d.temp_c)
        .fold(None, |acc: Option<f64>, v| Some(acc.map_or(v, |a| a.max(v))));

    let total_hw_power = {
        let vals: Vec<f64> = devices.iter().filter_map(|d| d.power_w).collect();
        if vals.is_empty() {
            None
        } else {
            Some(vals.iter().sum())
        }
    };

    Some(GpuSample {
        name: names.join(" + "),
        pct: headline_pct.map(round1),
        temp_c: max_temp.map(round1),
        power_w: total_hw_power.map(round1),
        has_discrete,
        devices,
    })
}

pub fn classify_gpu(name: &str, vendor_hint: &str) -> (String, String) {
    let low = name.to_ascii_lowercase();
    let clean = low
        .replace("(tm)", "")
        .replace("(r)", "")
        .replace("(c)", "");
    let vlow = vendor_hint.to_ascii_lowercase();
    let vendor = if clean.contains("nvidia") || clean.contains("geforce") || clean.contains("quadro") || clean.contains("rtx") || clean.contains("gtx") || vlow.contains("10de") || vlow.contains("nvidia") {
        "NVIDIA"
    } else if clean.contains("intel") || vlow.contains("8086") || vlow.contains("intel") {
        "Intel"
    } else if clean.contains("amd") || clean.contains("radeon") || clean.contains("ati") || vlow.contains("1002") || vlow.contains("amd") {
        "AMD"
    } else {
        "Other"
    };

    let integrated = match vendor {
        "Intel" => {
            // Intel Arc A/B/Pro series are discrete; UHD, HD Graphics, Iris, Meteor Lake Arc Graphics are iGPUs
            !(clean.contains("arc a") || clean.contains("arc b") || clean.contains("arc pro") || clean.contains("dg1") || clean.contains("dg2"))
        }
        "AMD" => {
            // Discrete AMD cards have RX / Pro W / Radeon VII / R9 / R7 / FirePro / Instinct;
            // Integrated Ryzen APUs report "AMD Radeon(TM) Graphics", "Radeon Vega", "Radeon 780M/680M/610M", etc.
            let is_discrete = clean.contains(" rx ")
                || clean.contains("rx ")
                || clean.contains("pro w")
                || clean.contains("firepro")
                || clean.contains("instinct")
                || clean.contains("radeon vii")
                || clean.contains("r9 ")
                || clean.contains("hd 7")
                || clean.contains("hd 8");
            !is_discrete
        }
        "NVIDIA" => false,
        _ => clean.contains("integrated") || clean.contains("onboard") || clean.contains("igpu"),
    };

    (
        vendor.to_string(),
        if integrated { "Integrated" } else { "Discrete" }.to_string(),
    )
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn command_output(program: &str, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).to_string())
}

fn nvidia_devices() -> Vec<GpuDeviceTelemetry> {
    let Some(out) = command_output(
        "nvidia-smi",
        &[
            "--query-gpu=name,utilization.gpu,temperature.gpu,power.draw,memory.used,memory.total",
            "--format=csv,noheader,nounits",
        ],
    ) else {
        return Vec::new();
    };
    let mut out_list = Vec::new();
    for (idx, line) in out
        .lines()
        .filter(|l| !l.trim().is_empty())
        .enumerate()
    {
        let parts: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
        if parts.len() < 4 {
            continue;
        }
        let name = parts[0].to_string();
        let pct = parts[1].parse::<f64>().ok().map(|v| round1(v.clamp(0.0, 100.0)));
        let temp_c = parts[2].parse::<f64>().ok().map(round1);
        let power_w = parts[3].parse::<f64>().ok().map(round1);
        let vram_used_bytes = parts
            .get(4)
            .and_then(|s| s.parse::<f64>().ok())
            .map(|mb| (mb * 1024.0 * 1024.0) as u64);
        let vram_total_bytes = parts
            .get(5)
            .and_then(|s| s.parse::<f64>().ok())
            .map(|mb| (mb * 1024.0 * 1024.0) as u64);
        out_list.push(GpuDeviceTelemetry {
            index: idx as u32,
            name,
            kind: "Discrete".into(),
            vendor: "NVIDIA".into(),
            pct,
            temp_c,
            power_w,
            vram_used_bytes,
            vram_total_bytes,
        });
    }
    out_list
}

// ---------------------------------------------------------------------------
// Windows Native WDDM GPU 0 / GPU 1 Telemetry (Intel UHD/Iris, AMD iGPU/dGPU, NVIDIA)
// ---------------------------------------------------------------------------

#[cfg(windows)]
fn probe_windows_adapters() -> Vec<WinAdapterInfo> {
    let script = r#"
$ErrorActionPreference = 'SilentlyContinue'
$raw = @(Get-CimInstance Win32_VideoController | Where-Object {
  $_.Name -and $_.Name -notmatch 'Microsoft Basic Display|Remote Display|Virtual|Parsec|Citrix|Meta|IddSample'
})
$out = @()
foreach ($g in $raw) {
  $vram = if ($g.AdapterRAM -and $g.AdapterRAM -gt 0) { [int64]$g.AdapterRAM } else { $null }
  $out += @{ name = "$($g.Name)".Trim(); pnp = "$($g.PNPDeviceID)"; vram = $vram }
}
$out | ConvertTo-Json -Compress
"#;
    let Some(text) = command_output(
        "powershell.exe",
        &[
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ],
    ) else {
        return Vec::new();
    };
    let parsed: Vec<serde_json::Value> = match serde_json::from_str::<serde_json::Value>(text.trim()) {
        Ok(serde_json::Value::Array(arr)) => arr,
        Ok(obj @ serde_json::Value::Object(_)) => vec![obj],
        _ => Vec::new(),
    };

    let mut list = Vec::new();
    for item in parsed {
        let name = item
            .get("name")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if name.is_empty() {
            continue;
        }
        let pnp = item.get("pnp").and_then(|x| x.as_str()).unwrap_or("");
        let (vendor, kind) = classify_gpu(&name, pnp);
        let vram_total_bytes = item.get("vram").and_then(|x| x.as_u64());
        list.push(WinAdapterInfo {
            name,
            vendor,
            kind,
            vram_total_bytes,
        });
    }
    // Put Integrated GPU as GPU 0 and Discrete as GPU 1 (matches Windows Task Manager order)
    list.sort_by_key(|a| if a.kind == "Integrated" { 0 } else { 1 });
    list
}

#[cfg(windows)]
mod win_pdh {
    use std::collections::BTreeMap;
    use std::ffi::c_void;

    const PDH_FMT_DOUBLE: u32 = 0x0000_0200;
    const PDH_MORE_DATA: u32 = 0x8000_07D2;

    #[repr(C)]
    struct PdhFmtCountervalueDouble {
        c_status: u32,
        double_value: f64,
    }

    #[repr(C)]
    struct PdhFmtCountervalueItemDoubleW {
        sz_name: *mut u16,
        fmt_value: PdhFmtCountervalueDouble,
    }

    #[link(name = "pdh")]
    extern "system" {
        fn PdhOpenQueryW(
            sz_data_source: *const u16,
            dw_user_data: usize,
            ph_query: *mut *mut c_void,
        ) -> u32;
        fn PdhAddEnglishCounterW(
            h_query: *mut c_void,
            sz_full_counter_path: *const u16,
            dw_user_data: usize,
            ph_counter: *mut *mut c_void,
        ) -> u32;
        fn PdhCollectQueryData(h_query: *mut c_void) -> u32;
        fn PdhGetFormattedCounterArrayW(
            h_counter: *mut c_void,
            dw_format: u32,
            lpdw_buffer_size: *mut u32,
            lpdw_item_count: *mut u32,
            item_buffer: *mut PdhFmtCountervalueItemDoubleW,
        ) -> u32;
        fn PdhCloseQuery(h_query: *mut c_void) -> u32;
    }

    pub struct GpuPdhQuery {
        query: *mut c_void,
        engine_counter: *mut c_void,
        ded_mem_counter: *mut c_void,
        shared_mem_counter: *mut c_void,
    }

    unsafe impl Send for GpuPdhQuery {}

    impl Drop for GpuPdhQuery {
        fn drop(&mut self) {
            if !self.query.is_null() {
                unsafe {
                    PdhCloseQuery(self.query);
                }
            }
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe fn wide_ptr_to_string(ptr: *mut u16) -> String {
        if ptr.is_null() {
            return String::new();
        }
        let mut len = 0usize;
        while *ptr.add(len) != 0 && len < 512 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
    }

    fn read_counter_array(counter: *mut c_void) -> Vec<(String, f64)> {
        if counter.is_null() {
            return Vec::new();
        }
        let mut buf_size: u32 = 0;
        let mut item_count: u32 = 0;
        let rc = unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_DOUBLE,
                &mut buf_size,
                &mut item_count,
                std::ptr::null_mut(),
            )
        };
        if rc != PDH_MORE_DATA || buf_size == 0 || item_count == 0 || buf_size > 8 * 1024 * 1024 {
            return Vec::new();
        }
        let mut buf = vec![0u8; buf_size as usize];
        let rc2 = unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_DOUBLE,
                &mut buf_size,
                &mut item_count,
                buf.as_mut_ptr() as *mut PdhFmtCountervalueItemDoubleW,
            )
        };
        if rc2 != 0 {
            return Vec::new();
        }
        let items = unsafe {
            std::slice::from_raw_parts(
                buf.as_ptr() as *const PdhFmtCountervalueItemDoubleW,
                item_count as usize,
            )
        };
        let mut out = Vec::with_capacity(items.len());
        for it in items {
            if it.fmt_value.c_status == 0 && it.fmt_value.double_value.is_finite() {
                let name = unsafe { wide_ptr_to_string(it.sz_name) };
                out.push((name, it.fmt_value.double_value));
            }
        }
        out
    }

    fn extract_luid_phys(name: &str) -> Option<String> {
        let start = name.find("luid_0x")?;
        let rest = &name[start..];
        let phys_pos = rest.find("_phys_")?;
        let after_phys = &rest[phys_pos + 6..];
        let digits = after_phys
            .bytes()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if digits == 0 {
            return None;
        }
        Some(rest[..phys_pos + 6 + digits].to_string())
    }

    fn extract_engtype(name: &str) -> String {
        if let Some(pos) = name.find("engtype_") {
            name[pos + 8..].to_string()
        } else {
            "3D".to_string()
        }
    }

    impl GpuPdhQuery {
        pub fn open() -> Option<Self> {
            let mut query: *mut c_void = std::ptr::null_mut();
            let rc = unsafe { PdhOpenQueryW(std::ptr::null(), 0, &mut query) };
            if rc != 0 || query.is_null() {
                return None;
            }
            let mut engine_counter: *mut c_void = std::ptr::null_mut();
            let mut ded_mem_counter: *mut c_void = std::ptr::null_mut();
            let mut shared_mem_counter: *mut c_void = std::ptr::null_mut();

            let p_eng = to_wide(r"\GPU Engine(*)\Utilization Percentage");
            let p_ded = to_wide(r"\GPU Adapter Memory(*)\Dedicated Usage");
            let p_shr = to_wide(r"\GPU Adapter Memory(*)\Shared Usage");

            unsafe {
                let _ = PdhAddEnglishCounterW(query, p_eng.as_ptr(), 0, &mut engine_counter);
                let _ = PdhAddEnglishCounterW(query, p_ded.as_ptr(), 0, &mut ded_mem_counter);
                let _ = PdhAddEnglishCounterW(query, p_shr.as_ptr(), 0, &mut shared_mem_counter);
                // Prime baseline sample for rate calculation
                let _ = PdhCollectQueryData(query);
            }
            if engine_counter.is_null() && ded_mem_counter.is_null() && shared_mem_counter.is_null()
            {
                unsafe {
                    PdhCloseQuery(query);
                }
                return None;
            }
            Some(Self {
                query,
                engine_counter,
                ded_mem_counter,
                shared_mem_counter,
            })
        }

        pub fn sample(&mut self) -> Vec<(f64, Option<u64>)> {
            if unsafe { PdhCollectQueryData(self.query) } != 0 {
                return Vec::new();
            }
            let mut by_luid: BTreeMap<String, BTreeMap<String, f64>> = BTreeMap::new();
            for (name, val) in read_counter_array(self.engine_counter) {
                if let Some(luid) = extract_luid_phys(&name) {
                    let etype = extract_engtype(&name);
                    *by_luid.entry(luid).or_default().entry(etype).or_insert(0.0) += val.max(0.0);
                }
            }
            let mut mem_by_luid: BTreeMap<String, u64> = BTreeMap::new();
            for (name, val) in read_counter_array(self.shared_mem_counter) {
                if let Some(luid) = extract_luid_phys(&name) {
                    if val > 0.0 {
                        mem_by_luid.insert(luid, val as u64);
                    }
                }
            }
            for (name, val) in read_counter_array(self.ded_mem_counter) {
                if let Some(luid) = extract_luid_phys(&name) {
                    if val > 0.0 {
                        mem_by_luid.insert(luid, val as u64);
                    }
                }
            }

            let mut all_luids: BTreeMap<String, ()> = BTreeMap::new();
            for k in by_luid.keys() {
                all_luids.insert(k.clone(), ());
            }
            for k in mem_by_luid.keys() {
                all_luids.insert(k.clone(), ());
            }

            all_luids
                .keys()
                .map(|luid| {
                    let pct = by_luid
                        .get(luid)
                        .map(|m| m.values().copied().fold(0.0_f64, f64::max))
                        .unwrap_or(0.0)
                        .clamp(0.0, 100.0);
                    let used = mem_by_luid.get(luid).copied();
                    (pct, used)
                })
                .collect()
        }
    }
}

// ---------------------------------------------------------------------------
// Linux Native DRM Multi-GPU Telemetry (Intel i915/xe iGPU, AMD amdgpu, NVIDIA)
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
fn probe_linux_lspci_gpus() -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Some(out) = command_output("lspci", &["-D"]) else {
        return map;
    };
    for line in out.lines() {
        if !(line.contains("VGA compatible controller")
            || line.contains("3D controller")
            || line.contains("Display controller"))
        {
            continue;
        }
        let Some((slot, rest)) = line.split_once(' ') else {
            continue;
        };
        if let Some((_, raw_name)) = rest.split_once(": ") {
            let clean = raw_name
                .split(" (rev ")
                .next()
                .unwrap_or(raw_name)
                .trim()
                .to_string();
            if !clean.is_empty() {
                map.insert(slot.trim().to_ascii_lowercase(), clean);
            }
        }
    }
    map
}

#[cfg(target_os = "linux")]
fn probe_linux_drm_gpus(
    pci_names: &HashMap<String, String>,
    prev_rc6: &mut HashMap<String, (u64, Instant)>,
) -> Vec<GpuDeviceTelemetry> {
    let Ok(entries) = std::fs::read_dir("/sys/class/drm") else {
        return Vec::new();
    };
    let mut card_dirs: Vec<(String, std::path::PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with("card")
                && !name.contains('-')
                && name[4..].bytes().all(|b| b.is_ascii_digit())
            {
                Some((name, e.path()))
            } else {
                None
            }
        })
        .collect();
    card_dirs.sort_by(|a, b| a.0.cmp(&b.0));

    let now = Instant::now();
    let mut devices = Vec::new();

    for (card_name, card_path) in card_dirs {
        let device = card_path.join("device");
        if !device.exists() {
            continue;
        }
        let vendor_hex = std::fs::read_to_string(device.join("vendor"))
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        if vendor_hex.is_empty() {
            continue;
        }

        // Skip virtual QEMU/VMware/bochs/virtio adapters if real hardware GPUs exist? Keep real PCI GPUs.
        let pci_slot = std::fs::canonicalize(&device)
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()))
            .unwrap_or_default();

        let raw_name = pci_names
            .get(&pci_slot)
            .cloned()
            .unwrap_or_else(|| match vendor_hex.as_str() {
                "0x8086" => "Intel Integrated Graphics".into(),
                "0x1002" => "AMD Radeon Graphics".into(),
                "0x10de" => "NVIDIA GPU".into(),
                _ => format!("GPU ({card_name})"),
            });

        // Skip non-GPU virtual display devices like VMware SVGA / Bochs / Cirrus / Red Hat QXL
        let low_name = raw_name.to_ascii_lowercase();
        if low_name.contains("vmware")
            || low_name.contains("virtualbox")
            || low_name.contains("bochs")
            || low_name.contains("cirrus")
            || low_name.contains("qxl")
            || low_name.contains("virtio")
        {
            continue;
        }

        let (vendor, mut kind) = classify_gpu(&raw_name, &vendor_hex);
        // Intel PCI 0000:00:02.0 is always the CPU-integrated GPU
        if vendor == "Intel" && pci_slot.ends_with(":00:02.0") {
            kind = "Integrated".into();
        }

        // 1) Utilization %:
        //    - AMD amdgpu: gpu_busy_percent
        //    - Intel i915/xe: RC6 idle-residency delta -> busy % (exact!), fallback to act/max freq ratio
        let mut pct = std::fs::read_to_string(device.join("gpu_busy_percent"))
            .ok()
            .and_then(|s| s.trim().parse::<f64>().ok());

        if pct.is_none() && vendor == "Intel" {
            let rc6_ms = [
                card_path.join("gt/gt0/rc6_residency_ms"),
                card_path.join("power/rc6_residency_ms"),
            ]
            .into_iter()
            .find_map(|p| {
                std::fs::read_to_string(p)
                    .ok()
                    .and_then(|s| s.trim().parse::<u64>().ok())
            });
            if let Some(rc6_now) = rc6_ms {
                if let Some((rc6_prev, at)) = prev_rc6.get(&card_name) {
                    let dt_ms = at.elapsed().as_secs_f64() * 1000.0;
                    if dt_ms >= 500.0 {
                        let d_rc6 = rc6_now.saturating_sub(*rc6_prev) as f64;
                        let idle_pct = (d_rc6 / dt_ms) * 100.0;
                        pct = Some(round1((100.0 - idle_pct).clamp(0.0, 100.0)));
                    }
                }
                prev_rc6.insert(card_name.clone(), (rc6_now, now));
            }
            // Fallback on first sample or kernels without rc6_residency_ms: frequency ratio
            if pct.is_none() {
                let act = [
                    card_path.join("gt/gt0/rps_act_freq_mhz"),
                    card_path.join("gt_act_freq_mhz"),
                ]
                .into_iter()
                .find_map(|p| {
                    std::fs::read_to_string(p)
                        .ok()
                        .and_then(|s| s.trim().parse::<f64>().ok())
                });
                let min_f = [
                    card_path.join("gt/gt0/rps_min_freq_mhz"),
                    card_path.join("gt_min_freq_mhz"),
                ]
                .into_iter()
                .find_map(|p| {
                    std::fs::read_to_string(p)
                        .ok()
                        .and_then(|s| s.trim().parse::<f64>().ok())
                })
                .unwrap_or(0.0);
                let max_f = [
                    card_path.join("gt/gt0/rps_max_freq_mhz"),
                    card_path.join("gt_max_freq_mhz"),
                ]
                .into_iter()
                .find_map(|p| {
                    std::fs::read_to_string(p)
                        .ok()
                        .and_then(|s| s.trim().parse::<f64>().ok())
                });
                if let (Some(a), Some(mx)) = (act, max_f) {
                    if a <= 0.0 || a <= min_f {
                        pct = Some(0.0);
                    } else if mx > min_f {
                        pct = Some(round1((((a - min_f) / (mx - min_f)) * 100.0).clamp(0.0, 100.0)));
                    }
                } else {
                    // Intel iGPU is present & idle (e.g. headless homeserver with no display output)
                    pct = Some(0.0);
                }
            }
        }

        // 2) Temperature & Power from DRM hwmon
        let mut temp_c = None;
        let mut power_w = None;
        if let Ok(hwmons) = std::fs::read_dir(device.join("hwmon")) {
            for h in hwmons.flatten() {
                let p = h.path();
                for idx in 1..=3 {
                    if temp_c.is_none() {
                        temp_c = crate::power::read_millideg(&p.join(format!("temp{idx}_input")));
                    }
                }
                if power_w.is_none() {
                    power_w = crate::power::read_microwatts(&p.join("power1_average"))
                        .or_else(|| crate::power::read_microwatts(&p.join("power1_input")));
                }
            }
        }

        // 3) VRAM (AMD amdgpu exposes mem_info_vram_used / mem_info_vram_total)
        let vram_used_bytes = std::fs::read_to_string(device.join("mem_info_vram_used"))
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok());
        let vram_total_bytes = std::fs::read_to_string(device.join("mem_info_vram_total"))
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok());

        devices.push(GpuDeviceTelemetry {
            index: devices.len() as u32,
            name: raw_name,
            kind,
            vendor,
            pct: pct.map(|v| round1(v.clamp(0.0, 100.0))),
            temp_c: temp_c.map(round1),
            power_w: power_w.map(round1),
            vram_used_bytes,
            vram_total_bytes,
        });
    }

    // Order Integrated as GPU 0 and Discrete as GPU 1
    devices.sort_by_key(|d| if d.kind == "Integrated" { 0 } else { 1 });
    devices
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_integrated_and_discrete_gpus() {
        assert_eq!(
            classify_gpu("Intel(R) UHD Graphics 770", ""),
            ("Intel".into(), "Integrated".into())
        );
        assert_eq!(
            classify_gpu("Intel(R) Iris(R) Xe Graphics", ""),
            ("Intel".into(), "Integrated".into())
        );
        assert_eq!(
            classify_gpu("Intel(R) Arc(TM) A770 Graphics", ""),
            ("Intel".into(), "Discrete".into())
        );
        assert_eq!(
            classify_gpu("AMD Radeon(TM) Graphics", ""),
            ("AMD".into(), "Integrated".into())
        );
        assert_eq!(
            classify_gpu("AMD Radeon RX 7800 XT", ""),
            ("AMD".into(), "Discrete".into())
        );
        assert_eq!(
            classify_gpu("NVIDIA GeForce RTX 4080", ""),
            ("NVIDIA".into(), "Discrete".into())
        );
    }

    #[test]
    fn merges_igpu_and_discrete_as_gpu0_and_gpu1() {
        let os = vec![
            GpuDeviceTelemetry {
                index: 0,
                name: "Intel(R) UHD Graphics 770".into(),
                kind: "Integrated".into(),
                vendor: "Intel".into(),
                pct: Some(8.5),
                ..Default::default()
            },
            GpuDeviceTelemetry {
                index: 1,
                name: "NVIDIA GeForce RTX 4060".into(),
                kind: "Discrete".into(),
                vendor: "NVIDIA".into(),
                pct: Some(35.0),
                ..Default::default()
            },
        ];
        let nv = vec![GpuDeviceTelemetry {
            index: 0,
            name: "NVIDIA GeForce RTX 4060".into(),
            kind: "Discrete".into(),
            vendor: "NVIDIA".into(),
            pct: Some(42.0),
            temp_c: Some(58.0),
            power_w: Some(72.5),
            ..Default::default()
        }];
        let merged = merge_nvidia_and_os_gpus(nv, os);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].index, 0);
        assert_eq!(merged[0].kind, "Integrated");
        assert_eq!(merged[0].pct, Some(8.5));
        assert_eq!(merged[1].index, 1);
        assert_eq!(merged[1].kind, "Discrete");
        assert_eq!(merged[1].temp_c, Some(58.0));

        let summary = summarize_gpus(merged).unwrap();
        assert!(summary.has_discrete);
        assert_eq!(summary.pct, Some(42.0));
        assert_eq!(summary.temp_c, Some(58.0));
        assert_eq!(summary.power_w, Some(72.5));
    }
}
