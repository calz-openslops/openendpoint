use crate::config::AgentSettings;
use crate::gpu::{GpuSample, GpuSampler};
use crate::power::CpuPowerSampler;
#[cfg(target_os = "linux")]
use crate::power::read_millideg;
use phoenix_common::MetricsSample;
use serde::Deserialize;
use serde_json::json;
use std::time::Instant;
#[cfg(windows)]
use std::time::Duration;
use sysinfo::{Components, Disks, Networks, System};

#[derive(Deserialize)]
struct FpsOverlay {
    #[serde(default)]
    avg: Option<f64>,
    #[serde(default)]
    max: Option<f64>,
    #[serde(default, alias = "1pct_low", alias = "one_percent_low", alias = "low_1")]
    low1: Option<f64>,
}

pub struct Collector {
    sys: System,
    prev_net: Option<(u64, u64, Instant)>,
    prev_disk: Option<(u64, u64, Instant)>,
    cpu_power: CpuPowerSampler,
    gpu: GpuSampler,
    last_gpu: Option<GpuSample>,
    /// Cached ACPI thermal-zone reading (Windows fallback, refreshed once a minute).
    wmi_temp: Option<(Instant, Option<f64>)>,
}

impl Collector {
    pub fn new() -> Self {
        let mut sys = System::new_all();
        sys.refresh_all();
        Self {
            sys,
            prev_net: None,
            prev_disk: None,
            cpu_power: CpuPowerSampler::new(),
            gpu: GpuSampler::new(),
            last_gpu: None,
            wmi_temp: None,
        }
    }

    pub fn collect(&mut self, cfg: &AgentSettings) -> MetricsSample {
        let now = phoenix_common::now_ms();
        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        let cpu_pct = self.sys.global_cpu_usage() as f64;
        let mem_used = self.sys.used_memory();
        let mem_total = self.sys.total_memory();
        let swap_used = self.sys.used_swap();
        let swap_total = self.sys.total_swap();
        let load1 = System::load_average().one;
        let uptime_s = System::uptime();

        // --- network throughput ---
        let mut net_rx_total = 0u64;
        let mut net_tx_total = 0u64;
        for (name, data) in Networks::new_with_refreshed_list().iter() {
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
        for disk in Disks::new_with_refreshed_list().iter() {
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
        // Linux hwmon is the most reliable source: it names the driver
        // (coretemp, k10temp, zenpower, amdgpu …) and exposes package/Tctl
        // sensors even on systems where sysinfo only sees generic zones.
        #[cfg(target_os = "linux")]
        let (mut cpu_temp, mut gpu_temp_comp) = linux_hwmon_temps();
        #[cfg(not(target_os = "linux"))]
        let (mut cpu_temp, mut gpu_temp_comp) = (None, None);

        // Fill gaps with sysinfo components (primary source on Windows/macOS).
        let (comp_cpu, comp_gpu) = component_temps();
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
        // Whole-system estimate: base platform + CPU + GPU. Documented in the UI
        // as an estimate when hardware counters are not exposed by the OS.
        let system_power_w = cfg.system_base_w + cpu_power_w + gpu_power_w.unwrap_or(0.0);
        let mut source = String::new();
        source.push_str(if rapl.is_some() { "rapl" } else { "est" });
        if gpu.is_some() {
            source.push_str(if gpu.as_ref().and_then(|g| g.power_w).is_some() { "+gpu-hw" } else { "+gpu-est" });
        }
        source.push_str("+base");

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
            process_count: Some(self.sys.processes().len() as u64),
            fps_avg,
            fps_max,
            fps_low1,
            extra,
        }
    }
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

/// Classify generic sysinfo components. Linux usually gets better data from
/// `linux_hwmon_temps`; this is the primary path on Windows/macOS.
fn component_temps() -> (Option<f64>, Option<f64>) {
    let mut cpu: Option<f64> = None;
    let mut gpu: Option<f64> = None;
    for component in Components::new_with_refreshed_list().iter() {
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

/// Read CPU and GPU temperatures directly from `/sys/class/hwmon`.
///
/// This covers Intel `coretemp`, AMD `k10temp`/`zenpower`, ARM `cpu_thermal`,
/// motherboard Super-I/O chips (`CPUTIN`) and GPU drivers. Generic ACPI zones
/// are used only when no named CPU sensor exists.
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
    /// ACPI thermal zones via WMI, sampled at most once a minute. Used when
    /// sysinfo does not expose a named CPU component (common on Windows).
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
    // Only count whole block devices (not partitions) to avoid double counting.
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
        if !devices.contains(name) || name.starts_with("loop") || name.starts_with("ram") || name.starts_with("zram") {
            continue;
        }
        if let (Ok(sectors_read), Ok(sectors_written)) = (parts[5].parse::<u64>(), parts[9].parse::<u64>()) {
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

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::linux_hwmon_temps_from;
    use std::fs;
    use std::path::Path;

    fn write_sensor(dir: &Path, name: &str, index: u32, label: &str, millideg: i64) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("name"), format!("{name}\n")).unwrap();
        fs::write(dir.join(format!("temp{index}_input")), format!("{millideg}\n")).unwrap();
        fs::write(dir.join(format!("temp{index}_label")), format!("{label}\n")).unwrap();
    }

    #[test]
    fn hwmon_classifies_cpu_and_gpu_sensors() {
        let base = std::env::temp_dir().join(format!(
            "phoenix-hwmon-test-{}-{}",
            std::process::id(),
            phoenix_common::now_ms()
        ));
        write_sensor(&base.join("hwmon0"), "coretemp", 1, "Package id 0", 45_000);
        write_sensor(&base.join("hwmon0"), "coretemp", 2, "Core 0", 51_000);
        write_sensor(&base.join("hwmon1"), "amdgpu", 1, "edge", 62_000);
        write_sensor(&base.join("hwmon2"), "nct6775", 1, "CPUTIN", 40_000);

        let (cpu, gpu) = linux_hwmon_temps_from(&base);
        assert_eq!(cpu, Some(51.0));
        assert_eq!(gpu, Some(62.0));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn hwmon_falls_back_to_acpi_only() {
        let base = std::env::temp_dir().join(format!(
            "phoenix-hwmon-acpi-{}-{}",
            std::process::id(),
            phoenix_common::now_ms()
        ));
        write_sensor(&base.join("hwmon0"), "acpitz", 1, "", 37_500);
        let (cpu, gpu) = linux_hwmon_temps_from(&base);
        assert_eq!(cpu, Some(37.5));
        assert_eq!(gpu, None);
        let _ = fs::remove_dir_all(&base);
    }
}
