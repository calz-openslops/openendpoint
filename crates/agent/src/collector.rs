use crate::config::AgentSettings;
use crate::gpu::{GpuSample, GpuSampler};
use crate::power::CpuPowerSampler;
#[cfg(target_os = "linux")]
use crate::power::read_millideg;
use openendpoint_common::{HardwareInventory, MetricsSample};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use sysinfo::{Components, CpuRefreshKind, Disks, MemoryRefreshKind, Networks, RefreshKind, System};

#[derive(Deserialize)]
struct FpsOverlay {
    #[serde(default)]
    avg: Option<f64>,
    #[serde(default)]
    max: Option<f64>,
    #[serde(default, alias = "1pct_low", alias = "one_percent_low", alias = "low_1")]
    low1: Option<f64>,
}

#[derive(Default, Clone)]
struct BatterySample {
    pct: Option<f64>,
    health_pct: Option<f64>,
    cycles: Option<i32>,
    state: Option<String>,
}

pub struct Collector {
    sys: System,
    networks: Networks,
    disks: Disks,
    components: Components,
    last_list_refresh: Instant,
    prev_net: Option<(u64, u64, Instant)>,
    prev_disk: Option<(u64, u64, Instant)>,
    cpu_power: CpuPowerSampler,
    gpu: GpuSampler,
    last_gpu: Option<GpuSample>,
    /// Cached battery reading (sampled once a minute to keep CPU near zero).
    battery_cache: Option<(Instant, BatterySample)>,
    /// Cached ACPI thermal-zone reading (Windows fallback, refreshed once a minute).
    #[cfg(windows)]
    wmi_temp: Option<(Instant, Option<f64>)>,
}

impl Collector {
    pub fn new() -> Self {
        // Lightweight targeted initialization — avoids scanning all OS processes on old hardware.
        let mut sys = System::new_with_specifics(
            RefreshKind::nothing()
                .with_cpu(CpuRefreshKind::nothing().with_cpu_usage())
                .with_memory(MemoryRefreshKind::everything()),
        );
        sys.refresh_cpu_usage();
        let networks = Networks::new_with_refreshed_list();
        let disks = Disks::new_with_refreshed_list();
        let components = Components::new_with_refreshed_list();
        Self {
            sys,
            networks,
            disks,
            components,
            last_list_refresh: Instant::now(),
            prev_net: None,
            prev_disk: None,
            cpu_power: CpuPowerSampler::new(),
            gpu: GpuSampler::new(),
            last_gpu: None,
            battery_cache: None,
            #[cfg(windows)]
            wmi_temp: None,
        }
    }

    pub fn collect(&mut self, cfg: &AgentSettings) -> MetricsSample {
        let now = openendpoint_common::now_ms();
        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        let cpu_pct = self.sys.global_cpu_usage() as f64;
        let mem_used = self.sys.used_memory();
        let mem_total = self.sys.total_memory();
        let swap_used = self.sys.used_swap();
        let swap_total = self.sys.total_swap();
        let load1 = System::load_average().one;
        let uptime_s = System::uptime();

        // Refresh hardware interface/disk lists only every 10 minutes; update counters in-place each tick.
        if self.last_list_refresh.elapsed() >= Duration::from_secs(600) {
            self.networks.refresh(true);
            self.disks.refresh(true);
            self.components.refresh(true);
            self.last_list_refresh = Instant::now();
        } else {
            self.networks.refresh(false);
            self.disks.refresh(false);
            self.components.refresh(false);
        }

        // --- network throughput ---
        let mut net_rx_total = 0u64;
        let mut net_tx_total = 0u64;
        for (name, data) in self.networks.iter() {
            let n = name.to_ascii_lowercase();
            if n == "lo"
                || n.starts_with("docker")
                || n.starts_with("veth")
                || n.starts_with("br-")
                || n.starts_with("virbr")
                || n.starts_with("tun")
                || n.starts_with("tap")
            {
                continue;
            }
            net_rx_total += data.total_received();
            net_tx_total += data.total_transmitted();
        }
        let (net_rx_bps, net_tx_bps) = match self.prev_net {
            Some((prx, ptx, at)) => {
                let secs = at.elapsed().as_secs_f64().max(0.001);
                (
                    net_rx_total.saturating_sub(prx) as f64 / secs,
                    net_tx_total.saturating_sub(ptx) as f64 / secs,
                )
            }
            None => (0.0, 0.0),
        };
        self.prev_net = Some((net_rx_total, net_tx_total, Instant::now()));

        // --- disk space + throughput ---
        let mut disk_used = 0u64;
        let mut disk_total = 0u64;
        for disk in self.disks.iter() {
            if disk.total_space() > disk_total {
                disk_total = disk.total_space();
                disk_used = disk.total_space().saturating_sub(disk.available_space());
            }
        }
        let disk_totals = disk_io_totals();
        let (disk_read_bps, disk_write_bps) = match (disk_totals, self.prev_disk) {
            (Some((read, write)), Some((pread, pwrite, at))) => {
                let secs = at.elapsed().as_secs_f64().max(0.001);
                (
                    read.saturating_sub(pread) as f64 / secs,
                    write.saturating_sub(pwrite) as f64 / secs,
                )
            }
            _ => (0.0, 0.0),
        };
        if let Some((read, write)) = disk_totals {
            self.prev_disk = Some((read, write, Instant::now()));
        }

        // --- temperatures ---
        #[cfg(target_os = "linux")]
        let (mut cpu_temp, mut gpu_temp_comp) = linux_hwmon_temps();
        #[cfg(not(target_os = "linux"))]
        let (mut cpu_temp, mut gpu_temp_comp) = (None, None);

        let (comp_cpu, comp_gpu) = component_temps(&self.components);
        if cpu_temp.is_none() {
            cpu_temp = comp_cpu;
        }
        if gpu_temp_comp.is_none() {
            gpu_temp_comp = comp_gpu;
        }
        if cpu_temp.is_none() {
            cpu_temp = thermal_zone_temp();
        }
        #[cfg(windows)]
        if cpu_temp.is_none() {
            cpu_temp = self.windows_wmi_temp();
        }

        // --- GPU ---
        self.last_gpu = self.gpu.sample();
        let gpu = self.last_gpu.clone();
        let gpu_temp = gpu.as_ref().and_then(|g| g.temp_c).or(gpu_temp_comp);
        let gpu_pct = gpu.as_ref().and_then(|g| g.pct);

        // --- power ---
        let rapl = self.cpu_power.sample();
        let cpu_power_w = match rapl {
            Some(w) => w,
            None => cfg.cpu_tdp_w * (0.12 + 0.88 * (cpu_pct / 100.0).clamp(0.0, 1.0)),
        };
        let gpu_power_w = gpu.as_ref().map(|g| {
            g.power_w
                .unwrap_or_else(|| cfg.gpu_tdp_w * (g.pct.unwrap_or(0.0) / 100.0).clamp(0.0, 1.0))
        });
        let system_power_w = cfg.system_base_w + cpu_power_w + gpu_power_w.unwrap_or(0.0);
        let mut source = String::new();
        source.push_str(if rapl.is_some() { "rapl" } else { "est" });
        if gpu.is_some() {
            source.push_str(if gpu.as_ref().and_then(|g| g.power_w).is_some() {
                "+gpu-hw"
            } else {
                "+gpu-est"
            });
        }
        source.push_str("+base");

        // --- battery (cached 60s) ---
        let bat = self.sample_battery();

        let (fps_avg, fps_max, fps_low1) = read_fps(cfg.fps_file.as_deref());
        let extra = gpu.as_ref().map(|g| {
            json!({
                "gpu_name": g.name,
                "power_source": source,
            })
        });

        MetricsSample {
            ts: now,
            cpu_pct: round1(cpu_pct),
            mem_used,
            mem_total,
            swap_used,
            swap_total,
            load1: round2(load1),
            cpu_temp_c: cpu_temp.map(round1),
            gpu_temp_c: gpu_temp.map(round1),
            gpu_pct: gpu_pct.map(round1),
            gpu_power_w: gpu_power_w.map(round1),
            cpu_power_w: Some(round1(cpu_power_w)),
            system_power_w: Some(round1(system_power_w)),
            power_source: Some(source),
            net_rx_bps: round1(net_rx_bps),
            net_tx_bps: round1(net_tx_bps),
            disk_read_bps: round1(disk_read_bps),
            disk_write_bps: round1(disk_write_bps),
            disk_used,
            disk_total,
            uptime_s,
            process_count: cheap_process_count(),
            fps_avg,
            fps_max,
            fps_low1,
            battery_pct: bat.pct.map(round1),
            battery_health_pct: bat.health_pct.map(round1),
            battery_cycles: bat.cycles,
            battery_state: bat.state,
            extra,
        }
    }

    /// Collect hardware inventory snapshot (MAC addresses, CPU, RAM, HDD/SSD/M.2, HDMI/DP/VGA monitors).
    /// Called once at startup and periodically (every 30 min) so CPU usage stays minimal.
    pub fn collect_inventory(&mut self) -> HardwareInventory {
        self.sys.refresh_cpu_list(CpuRefreshKind::nothing());
        self.sys.refresh_memory();
        self.networks.refresh(true);

        let cpu_model = self.sys.cpus().first().map(|c| {
            let brand = c.brand().trim();
            let cores = self.sys.cpus().len();
            if brand.is_empty() {
                format!("{cores} vCPU")
            } else {
                format!("{brand} ({cores}T)")
            }
        });

        let mem_total = self.sys.total_memory();
        let ram_detail = if mem_total > 0 {
            let gb = mem_total as f64 / (1024.0 * 1024.0 * 1024.0);
            Some(format!("{:.0} GB", gb.round()))
        } else {
            None
        };

        let mut mac_addresses: Vec<Value> = Vec::new();
        for (name, data) in self.networks.iter() {
            let n = name.to_ascii_lowercase();
            if n == "lo"
                || n.starts_with("docker")
                || n.starts_with("veth")
                || n.starts_with("br-")
                || n.starts_with("virbr")
                || n.starts_with("loopback")
            {
                continue;
            }
            let mac = data.mac_address().to_string();
            if mac.is_empty() || mac == "00:00:00:00:00:00" {
                continue;
            }
            mac_addresses.push(json!({
                "interface": name,
                "mac": mac.to_uppercase(),
            }));
        }

        let storage_drives = collect_storage_drives();
        let monitors = collect_monitors();
        let gpu_model = self
            .last_gpu
            .as_ref()
            .map(|g| g.name.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(collect_gpu_model);

        HardwareInventory {
            mac_addresses,
            cpu_model,
            gpu_model,
            ram_detail,
            storage_drives,
            monitors,
        }
    }

    fn sample_battery(&mut self) -> BatterySample {
        const TTL: Duration = Duration::from_secs(60);
        if let Some((at, ref cached)) = self.battery_cache {
            if at.elapsed() < TTL {
                return cached.clone();
            }
        }
        let sample = read_battery();
        self.battery_cache = Some((Instant::now(), sample.clone()));
        sample
    }
}

#[cfg(target_os = "linux")]
fn cheap_process_count() -> Option<u64> {
    let entries = std::fs::read_dir("/proc").ok()?;
    let mut count = 0u64;
    for e in entries.flatten() {
        let name = e.file_name();
        let s = name.to_string_lossy();
        if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
            count += 1;
        }
    }
    Some(count)
}

#[cfg(not(target_os = "linux"))]
fn cheap_process_count() -> Option<u64> {
    None
}

// ---------------------------------------------------------------------------
// Battery lifespan & charge
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
fn read_battery() -> BatterySample {
    let Ok(entries) = std::fs::read_dir("/sys/class/power_supply") else {
        return BatterySample::default();
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let kind = std::fs::read_to_string(path.join("type"))
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        if kind != "battery" {
            continue;
        }
        let read_f64 = |f: &str| -> Option<f64> {
            std::fs::read_to_string(path.join(f))
                .ok()?
                .trim()
                .parse::<f64>()
                .ok()
        };
        let pct = read_f64("capacity");
        let full = read_f64("energy_full").or_else(|| read_f64("charge_full"));
        let design = read_f64("energy_full_design").or_else(|| read_f64("charge_full_design"));
        let health_pct = match (full, design) {
            (Some(f), Some(d)) if d > 0.0 => Some(((f / d) * 100.0).clamp(0.0, 100.0)),
            _ => None,
        };
        let cycles = std::fs::read_to_string(path.join("cycle_count"))
            .ok()
            .and_then(|s| s.trim().parse::<i32>().ok())
            .filter(|&c| c > 0);
        let state = std::fs::read_to_string(path.join("status"))
            .ok()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        return BatterySample {
            pct,
            health_pct,
            cycles,
            state,
        };
    }
    BatterySample::default()
}

#[cfg(windows)]
fn read_battery() -> BatterySample {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = r#"
$b = Get-CimInstance Win32_Battery -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $b) { exit 0 }
$static = Get-CimInstance -Namespace root/wmi -ClassName BatteryStaticData -ErrorAction SilentlyContinue | Select-Object -First 1
$full = Get-CimInstance -Namespace root/wmi -ClassName BatteryFullChargedCapacity -ErrorAction SilentlyContinue | Select-Object -First 1
$cyc = Get-CimInstance -Namespace root/wmi -ClassName BatteryCycleCount -ErrorAction SilentlyContinue | Select-Object -First 1
$health = $null
if ($static -and $full -and $static.DesignedCapacity -gt 0) {
  $health = [math]::Round(($full.FullChargedCapacity / $static.DesignedCapacity) * 100, 1)
}
$state = switch ($b.BatteryStatus) { 2 { 'charging' } 3 { 'full' } 1 { 'discharging' } default { 'ac' } }
@{ pct = $b.EstimatedChargeRemaining; health_pct = $health; cycles = ($cyc.CycleCount); state = $state } | ConvertTo-Json -Compress
"#;
    let Ok(out) = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    else {
        return BatterySample::default();
    };
    if !out.status.success() {
        return BatterySample::default();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let Ok(v) = serde_json::from_str::<Value>(text.trim()) else {
        return BatterySample::default();
    };
    BatterySample {
        pct: v.get("pct").and_then(|x| x.as_f64()),
        health_pct: v.get("health_pct").and_then(|x| x.as_f64()).map(|h| h.clamp(0.0, 100.0)),
        cycles: v.get("cycles").and_then(|x| x.as_i64()).map(|c| c as i32).filter(|&c| c > 0),
        state: v.get("state").and_then(|x| x.as_str()).map(|s| s.to_string()),
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
fn read_battery() -> BatterySample {
    BatterySample::default()
}

// ---------------------------------------------------------------------------
// Storage drives (HDD / SSD / M.2) & Monitors (HDMI / DP / VGA)
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
fn collect_storage_drives() -> Vec<Value> {
    let mut drives = Vec::new();
    let Ok(entries) = std::fs::read_dir("/sys/block") else {
        return drives;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("loop")
            || name.starts_with("ram")
            || name.starts_with("zram")
            || name.starts_with("dm-")
            || name.starts_with("sr")
        {
            continue;
        }
        let dir = entry.path();
        let sectors: u64 = std::fs::read_to_string(dir.join("size"))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        if sectors == 0 {
            continue;
        }
        let size_bytes = sectors.saturating_mul(512);
        let rotational = std::fs::read_to_string(dir.join("queue/rotational"))
            .unwrap_or_default()
            .trim()
            .to_string();
        let kind = if name.starts_with("nvme") {
            "M.2 NVMe"
        } else if rotational == "0" {
            "SSD"
        } else {
            "HDD"
        };
        let model = std::fs::read_to_string(dir.join("device/model"))
            .unwrap_or_default()
            .trim()
            .to_string();
        drives.push(json!({
            "model": if model.is_empty() { name.clone() } else { model },
            "kind": kind,
            "size_bytes": size_bytes,
            "interface": if name.starts_with("nvme") { "NVMe" } else { "SATA" },
        }));
    }
    drives
}

#[cfg(windows)]
fn collect_storage_drives() -> Vec<Value> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = r#"
$disks = @(Get-PhysicalDisk -ErrorAction SilentlyContinue | ForEach-Object {
  $kind = if ($_.BusType -eq 'NVMe') { 'M.2 NVMe' } elseif ($_.MediaType -eq 'SSD') { 'SSD' } elseif ($_.MediaType -eq 'HDD') { 'HDD' } else { 'Drive' }
  @{ model = $_.FriendlyName; kind = $kind; size_bytes = [int64]$_.Size; interface = "$($_.BusType)" }
})
$disks | ConvertTo-Json -Compress
"#;
    let Ok(out) = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    match serde_json::from_str::<Value>(text.trim()) {
        Ok(Value::Array(arr)) => arr,
        Ok(obj @ Value::Object(_)) => vec![obj],
        _ => Vec::new(),
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
fn collect_storage_drives() -> Vec<Value> {
    Vec::new()
}

#[cfg(target_os = "linux")]
fn collect_monitors() -> Vec<Value> {
    let mut monitors = Vec::new();
    let Ok(entries) = std::fs::read_dir("/sys/class/drm") else {
        return monitors;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with("card") || !name.contains('-') {
            continue;
        }
        let dir = entry.path();
        let status = std::fs::read_to_string(dir.join("status"))
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        if status != "connected" {
            continue;
        }
        let port = if name.contains("HDMI") {
            "HDMI"
        } else if name.contains("eDP") {
            "eDP"
        } else if name.contains("DP") {
            "DP"
        } else if name.contains("VGA") {
            "VGA"
        } else if name.contains("DVI") {
            "DVI"
        } else {
            "Display"
        };
        let resolution = std::fs::read_to_string(dir.join("modes"))
            .ok()
            .and_then(|s| s.lines().next().map(|l| l.trim().to_string()))
            .unwrap_or_default();
        let display_name = std::fs::read(dir.join("edid"))
            .ok()
            .and_then(|bytes| parse_edid_name(&bytes))
            .unwrap_or_else(|| name.clone());
        monitors.push(json!({
            "name": display_name,
            "port": port,
            "resolution": resolution,
        }));
    }
    monitors
}

#[cfg(target_os = "linux")]
fn parse_edid_name(edid: &[u8]) -> Option<String> {
    if edid.len() < 128 {
        return None;
    }
    // Check 4 standard 18-byte descriptor blocks starting at offset 54 for Monitor Name (tag 0xFC)
    for idx in 0..4 {
        let off = 54 + idx * 18;
        if off + 18 <= edid.len() && edid[off] == 0 && edid[off + 1] == 0 && edid[off + 3] == 0xFC {
            let raw = &edid[off + 5..off + 18];
            let s: String = raw
                .iter()
                .take_while(|&&b| b != 0x0A && b != 0x00)
                .filter(|&&b| b.is_ascii_graphic() || b == b' ')
                .map(|&b| b as char)
                .collect();
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

#[cfg(windows)]
fn collect_monitors() -> Vec<Value> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = r#"
$ids = @(Get-CimInstance -Namespace root/wmi -ClassName WmiMonitorID -ErrorAction SilentlyContinue)
$conns = @(Get-CimInstance -Namespace root/wmi -ClassName WmiMonitorConnectionParams -ErrorAction SilentlyContinue)
$out = @()
foreach ($m in $ids) {
  $name = ([System.Text.Encoding]::ASCII.GetString(($m.UserFriendlyName | Where-Object { $_ -ne 0 }))).Trim()
  if (-not $name) { $name = 'Monitor' }
  $c = $conns | Where-Object { $_.InstanceName -eq $m.InstanceName } | Select-Object -First 1
  $port = switch ($c.VideoOutputTechnology) {
    0 { 'VGA' } 4 { 'DVI' } 5 { 'HDMI' } 10 { 'DP' } 11 { 'eDP' } default { 'Display' }
  }
  $out += @{ name = $name; port = $port; resolution = '' }
}
$out | ConvertTo-Json -Compress
"#;
    let Ok(out) = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    match serde_json::from_str::<Value>(text.trim()) {
        Ok(Value::Array(arr)) => arr,
        Ok(obj @ Value::Object(_)) => vec![obj],
        _ => Vec::new(),
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
fn collect_monitors() -> Vec<Value> {
    Vec::new()
}

#[cfg(windows)]
fn collect_gpu_model() -> Option<String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = r#"
$gpus = @(Get-CimInstance Win32_VideoController -ErrorAction SilentlyContinue |
  Where-Object { $_.Name -and $_.Name -notmatch 'Microsoft Basic Display|Remote Display|Virtual' } |
  Select-Object -ExpandProperty Name -Unique)
if (-not $gpus) {
  $gpus = @(Get-CimInstance Win32_VideoController -ErrorAction SilentlyContinue |
    Where-Object { $_.Name } |
    Select-Object -ExpandProperty Name -Unique)
}
($gpus -join ' + ')
"#;
    let out = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() { None } else { Some(s) }
}

#[cfg(target_os = "linux")]
fn collect_gpu_model() -> Option<String> {
    if let Ok(out) = std::process::Command::new("nvidia-smi")
        .args(["--query-gpu=name", "--format=csv,noheader"])
        .output()
    {
        if out.status.success() {
            let names: Vec<String> = String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(String::from)
                .collect();
            if !names.is_empty() {
                return Some(names.join(" + "));
            }
        }
    }
    if let Ok(out) = std::process::Command::new("lspci").output() {
        if out.status.success() {
            let names: Vec<String> = String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter(|l| l.contains("VGA compatible controller") || l.contains("3D controller"))
                .filter_map(|l| l.split(": ").nth(1))
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if !names.is_empty() {
                return Some(names.join(" + "));
            }
        }
    }
    None
}

#[cfg(not(any(target_os = "linux", windows)))]
fn collect_gpu_model() -> Option<String> {
    None
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}
fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn read_fps(path: Option<&str>) -> (Option<f64>, Option<f64>, Option<f64>) {
    let Some(path) = path.filter(|p| !p.is_empty()) else {
        return (None, None, None);
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return (None, None, None);
    };
    match serde_json::from_str::<FpsOverlay>(&text) {
        Ok(f) => (f.avg, f.max, f.low1),
        Err(_) => (None, None, None),
    }
}

fn is_gpu_label(label: &str) -> bool {
    label.contains("gpu")
        || label.contains("nvidia")
        || label.contains("amdgpu")
        || label.contains("radeon")
        || label.contains("nouveau")
        || label.contains("junction")
        || label.contains("hotspot")
        || label.contains("mem temp")
}

fn is_cpu_label(label: &str) -> bool {
    label.contains("cpu")
        || label.contains("core")
        || label.contains("package")
        || label.contains("tctl")
        || label.contains("tdie")
        || label.contains("ccd")
        || label.contains("k10temp")
        || label.contains("zenpower")
        || label.contains("soc")
}

fn component_temps(components: &Components) -> (Option<f64>, Option<f64>) {
    let mut cpu: Option<f64> = None;
    let mut gpu: Option<f64> = None;
    for component in components.iter() {
        let Some(t) = component.temperature().map(|t| t as f64) else {
            continue;
        };
        if !(t > -20.0 && t < 150.0) {
            continue;
        }
        let label = component.label().to_ascii_lowercase();
        if is_gpu_label(&label) {
            gpu = Some(gpu.map_or(t, |v: f64| v.max(t)));
        } else if is_cpu_label(&label) {
            cpu = Some(cpu.map_or(t, |v: f64| v.max(t)));
        }
    }
    (cpu, gpu)
}

#[cfg(target_os = "linux")]
fn linux_hwmon_temps() -> (Option<f64>, Option<f64>) {
    linux_hwmon_temps_from(std::path::Path::new("/sys/class/hwmon"))
}

#[cfg(target_os = "linux")]
fn linux_hwmon_temps_from(root: &std::path::Path) -> (Option<f64>, Option<f64>) {
    let mut cpu: Option<f64> = None;
    let mut gpu: Option<f64> = None;
    let mut acpi: Option<f64> = None;
    let Ok(entries) = std::fs::read_dir(root) else {
        return (None, None);
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        let driver = std::fs::read_to_string(dir.join("name"))
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let gpu_driver = driver.contains("amdgpu")
            || driver.contains("radeon")
            || driver.contains("nouveau")
            || driver.contains("nvidia");
        let cpu_driver = driver.contains("coretemp")
            || driver.contains("k10temp")
            || driver.contains("zenpower")
            || driver.contains("fam15h")
            || driver.contains("via_cputemp")
            || driver.contains("cpu")
            || driver.contains("soc");
        let acpi_driver = driver.contains("acpi");
        let Ok(files) = std::fs::read_dir(&dir) else {
            continue;
        };
        for file in files.flatten() {
            let name = file.file_name().to_string_lossy().to_string();
            if !name.starts_with("temp") || !name.ends_with("_input") {
                continue;
            }
            let Some(t) = read_millideg(&file.path()) else {
                continue;
            };
            let label = std::fs::read_to_string(dir.join(name.replace("_input", "_label")))
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            if gpu_driver || is_gpu_label(&label) {
                gpu = Some(gpu.map_or(t, |v: f64| v.max(t)));
            } else if cpu_driver || is_cpu_label(&label) {
                cpu = Some(cpu.map_or(t, |v: f64| v.max(t)));
            } else if acpi_driver {
                acpi = Some(acpi.map_or(t, |v: f64| v.max(t)));
            }
        }
    }
    (cpu.or(acpi), gpu)
}

#[cfg(target_os = "linux")]
fn thermal_zone_temp() -> Option<f64> {
    let entries = std::fs::read_dir("/sys/class/thermal").ok()?;
    let mut preferred = None;
    let mut acpi = None;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with("thermal_zone") {
            continue;
        }
        let zone_type = std::fs::read_to_string(entry.path().join("type"))
            .unwrap_or_default()
            .to_ascii_lowercase();
        if is_gpu_label(&zone_type) {
            continue;
        }
        let Some(t) = read_millideg(&entry.path().join("temp")) else {
            continue;
        };
        if is_cpu_label(&zone_type) || zone_type.contains("pkg") || zone_type.contains("x86") {
            preferred = Some(preferred.map_or(t, |v: f64| v.max(t)));
        } else if zone_type.contains("acpi") || zone_type.is_empty() {
            acpi = Some(acpi.map_or(t, |v: f64| v.max(t)));
        }
    }
    preferred.or(acpi)
}

#[cfg(not(target_os = "linux"))]
fn thermal_zone_temp() -> Option<f64> {
    None
}

#[cfg(windows)]
impl Collector {
    fn windows_wmi_temp(&mut self) -> Option<f64> {
        const TTL: Duration = Duration::from_secs(60);
        if let Some((at, value)) = self.wmi_temp {
            if at.elapsed() < TTL {
                return value;
            }
        }
        let value = read_windows_wmi_temp();
        self.wmi_temp = Some((Instant::now(), value));
        value
    }
}

#[cfg(windows)]
fn read_windows_wmi_temp() -> Option<f64> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = "\
$v = Get-CimInstance -Namespace root/wmi -ClassName MSAcpi_ThermalZoneTemperature \
-ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty CurrentTemperature; \
if ($v) { [math]::Round(($v / 10) - 273.15, 1) }";
    let output = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let celsius: f64 = text.trim().replace(',', ".").parse().ok()?;
    if celsius > -20.0 && celsius < 150.0 {
        Some(celsius)
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
fn disk_io_totals() -> Option<(u64, u64)> {
    let mut devices = std::collections::HashSet::new();
    if let Ok(entries) = std::fs::read_dir("/sys/block") {
        for entry in entries.flatten() {
            devices.insert(entry.file_name().to_string_lossy().to_string());
        }
    }
    let content = std::fs::read_to_string("/proc/diskstats").ok()?;
    let mut read_bytes = 0u64;
    let mut write_bytes = 0u64;
    for line in content.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 10 {
            continue;
        }
        let name = parts[2];
        if !devices.contains(name)
            || name.starts_with("loop")
            || name.starts_with("ram")
            || name.starts_with("zram")
        {
            continue;
        }
        if let (Ok(sectors_read), Ok(sectors_written)) =
            (parts[5].parse::<u64>(), parts[9].parse::<u64>())
        {
            read_bytes += sectors_read.saturating_mul(512);
            write_bytes += sectors_written.saturating_mul(512);
        }
    }
    Some((read_bytes, write_bytes))
}

#[cfg(not(target_os = "linux"))]
fn disk_io_totals() -> Option<(u64, u64)> {
    None
}
