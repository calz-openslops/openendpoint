use crate::config::AgentSettings;
use crate::fps::FpsMonitor;
use crate::gpu::{GpuSample, GpuSampler};
use crate::power::CpuPowerSampler;
#[cfg(target_os = "linux")]
use crate::power::read_millideg;
use openendpoint_common::{
    DeviceLocation, HardwareInventory, MetricsSample, StorageDriveTelemetry,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use sysinfo::{Components, CpuRefreshKind, Disks, MemoryRefreshKind, Networks, RefreshKind, System};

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
    fps: FpsMonitor,
    last_gpu: Option<GpuSample>,
    /// Cached computer / motherboard model (static hardware, probed once).
    cached_computer_model: Option<Option<String>>,
    /// Cached RAM details with manufacturer, DDR type & speed (static hardware, probed once).
    cached_ram_detail: Option<Option<String>>,
    /// Cached battery reading (sampled once a minute to keep CPU near zero).
    battery_cache: Option<(Instant, BatterySample)>,
    /// Cached static laptop battery health & cycle count (refreshed every 6h; never runs on desktops).
    #[cfg(windows)]
    win_battery_static: Option<(Instant, Option<f64>, Option<i32>)>,
    /// Cached ACPI thermal-zone reading (Windows fallback, refreshed once per 5 min when PawnIO unavailable).
    #[cfg(windows)]
    wmi_temp: Option<(Instant, Option<f64>)>,
    /// Native Microsoft-signed PawnIO CPU thermal & RAPL power reader (Windows).
    #[cfg(windows)]
    pawnio: crate::pawnio::PawnIoCpuSensor,
    /// Cached internal motherboard storage drive telemetry (usage, thermal, lifespan, throughput).
    storage_cache: Option<(Instant, Vec<StorageDriveTelemetry>)>,
    /// Static Windows physical disk topology & drive-letter mounts (probed once at startup + every 30m).
    #[cfg(windows)]
    win_static_drives: Option<(Instant, Vec<WinStaticDrive>)>,
    /// Native Win32 SMART thermal/lifespan cache per disk ID (refreshed every 120s when not gaming).
    #[cfg(windows)]
    win_smart_cache: HashMap<String, (Instant, crate::smart::DriveSmart)>,
    /// Native Win32 PDH PhysicalDisk throughput/busy counter handle (zero PowerShell!).
    #[cfg(windows)]
    win_disk_pdh: Option<win_disk_pdh::DiskPdhQuery>,
    #[cfg(windows)]
    win_disk_pdh_attempted: bool,
    /// Per-device Linux diskstats counters for read/write/busy throughput deltas.
    #[cfg(target_os = "linux")]
    prev_drive_io: HashMap<String, (u64, u64, u64, Instant)>,
    /// Cached Linux SMART lifespan/power-on hours (refreshed every 10 min).
    #[cfg(target_os = "linux")]
    linux_smart_cache: HashMap<String, (Instant, LinuxSmartInfo)>,
}

#[cfg(windows)]
#[derive(Clone)]
struct WinStaticDrive {
    id: String,
    model: String,
    kind: String,
    interface: String,
    mounts: Vec<String>,
    total_bytes: u64,
    health_status: String,
}

#[cfg(target_os = "linux")]
#[derive(Clone, Default)]
struct LinuxSmartInfo {
    temp_c: Option<f64>,
    lifespan_pct: Option<f64>,
    health_status: String,
    power_on_hours: Option<u64>,
    io_errors: Option<u64>,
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
        // On Windows, sysinfo::Components triggers COM/WMI thermal queries on every refresh;
        // PawnIO provides native zero-overhead CPU thermal/power sensors instead.
        #[cfg(windows)]
        let components = Components::new();
        #[cfg(not(windows))]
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
            fps: FpsMonitor::new(),
            last_gpu: None,
            cached_computer_model: None,
            cached_ram_detail: None,
            battery_cache: None,
            #[cfg(windows)]
            win_battery_static: None,
            #[cfg(windows)]
            wmi_temp: None,
            #[cfg(windows)]
            pawnio: crate::pawnio::PawnIoCpuSensor::new(),
            storage_cache: None,
            #[cfg(windows)]
            win_static_drives: None,
            #[cfg(windows)]
            win_smart_cache: HashMap::new(),
            #[cfg(windows)]
            win_disk_pdh: None,
            #[cfg(windows)]
            win_disk_pdh_attempted: false,
            #[cfg(target_os = "linux")]
            prev_drive_io: HashMap::new(),
            #[cfg(target_os = "linux")]
            linux_smart_cache: HashMap::new(),
        }
    }

    /// True while a 3D game is actively presenting frames (used to defer non-urgent background work).
    pub fn is_gaming_active(&self) -> bool {
        self.fps.is_gaming_active()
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
            #[cfg(not(windows))]
            self.components.refresh(true);
            self.last_list_refresh = Instant::now();
        } else {
            self.networks.refresh(false);
            self.disks.refresh(false);
            #[cfg(not(windows))]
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

        // --- internal motherboard storage drives (usage, thermal, lifespan, I/O; excludes USB/external) ---
        let storage_drives = self.sample_storage_health();
        let (mut disk_read_bps, mut disk_write_bps) = (0.0_f64, 0.0_f64);
        let mut disk_used = 0u64;
        let mut disk_total = 0u64;
        if !storage_drives.is_empty() {
            for d in &storage_drives {
                let cap = if d.volume_total_bytes > 0 {
                    d.volume_total_bytes
                } else {
                    d.total_bytes
                };
                disk_total = disk_total.saturating_add(cap);
                disk_used = disk_used.saturating_add(d.used_bytes);
                disk_read_bps += d.read_bps.unwrap_or(0.0);
                disk_write_bps += d.write_bps.unwrap_or(0.0);
            }
        }
        if disk_total == 0 {
            for disk in self.disks.iter() {
                if disk.total_space() > disk_total {
                    disk_total = disk.total_space();
                    disk_used = disk.total_space().saturating_sub(disk.available_space());
                }
            }
        }
        if disk_read_bps == 0.0 && disk_write_bps == 0.0 {
            let disk_totals = disk_io_totals();
            let (r, w) = match (disk_totals, self.prev_disk) {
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
            disk_read_bps = r;
            disk_write_bps = w;
        }

        // --- temperatures & native Windows PawnIO CPU sensor ---
        #[cfg(target_os = "linux")]
        let (mut cpu_temp, mut gpu_temp_comp, pawnio_power_w) = {
            let (c, g) = linux_hwmon_temps();
            (c, g, None::<f64>)
        };
        #[cfg(windows)]
        let (mut cpu_temp, mut gpu_temp_comp, pawnio_power_w) = {
            let p = self.pawnio.sample();
            let c = p.cpu_temp_c.or_else(|| self.windows_wmi_temp());
            (c, None, p.cpu_power_w)
        };
        #[cfg(not(any(target_os = "linux", windows)))]
        let (mut cpu_temp, mut gpu_temp_comp, pawnio_power_w) = (None, None, None::<f64>);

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

        // --- GPU ---
        self.last_gpu = self.gpu.sample();
        let gpu = self.last_gpu.clone();
        let gpu_temp = gpu.as_ref().and_then(|g| g.temp_c).or(gpu_temp_comp);
        let gpu_pct = gpu.as_ref().and_then(|g| g.pct);

        // --- power ---
        let rapl = self.cpu_power.sample().or(pawnio_power_w);
        let cpu_power_w = match rapl {
            Some(w) => w,
            None => cfg.cpu_tdp_w * (0.12 + 0.88 * (cpu_pct / 100.0).clamp(0.0, 1.0)),
        };
        // Only apply discrete gpu_tdp_w estimation when a discrete GPU is present;
        // integrated GPUs share the CPU package so their wattage is already inside CPU RAPL.
        let gpu_power_w = gpu.as_ref().and_then(|g| {
            g.power_w.or_else(|| {
                if g.has_discrete {
                    Some(cfg.gpu_tdp_w * (g.pct.unwrap_or(0.0) / 100.0).clamp(0.0, 1.0))
                } else {
                    None
                }
            })
        });
        let system_power_w = cfg.system_base_w + cpu_power_w + gpu_power_w.unwrap_or(0.0);
        let mut source = String::new();
        source.push_str(if rapl.is_some() { "rapl" } else { "est" });
        if gpu_power_w.is_some() {
            source.push_str(if gpu.as_ref().and_then(|g| g.power_w).is_some() {
                "+gpu-hw"
            } else {
                "+gpu-est"
            });
        }
        source.push_str("+base");

        // --- battery (native Win32 GetSystemPowerStatus on Windows; sysfs on Linux) ---
        let bat = self.sample_battery();

        // --- Gaming FPS (built-in zero-overlay Windows ETW DXGI/D3D9 + optional fps_file override) ---
        let fps = self.fps.sample(cfg.fps_file.as_deref());
        let (fps_avg, fps_max, fps_low1) = (fps.avg, fps.max, fps.low1);

        let mut extra_map = serde_json::Map::new();
        extra_map.insert("power_source".into(), json!(source));
        if let Some(proc_name) = fps.process {
            extra_map.insert("fps_process".into(), json!(proc_name));
        }
        if let Some(g) = gpu.as_ref() {
            if !g.name.is_empty() {
                extra_map.insert("gpu_name".into(), json!(g.name));
            }
            if !g.devices.is_empty() {
                extra_map.insert("gpus".into(), json!(g.devices));
            }
        }
        if !storage_drives.is_empty() {
            extra_map.insert("storage_drives".into(), json!(storage_drives));
        }
        let extra = Some(Value::Object(extra_map));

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
        let ram_detail = if let Some(ref cached) = self.cached_ram_detail {
            cached.clone()
        } else {
            let detail = collect_ram_detail(mem_total);
            self.cached_ram_detail = Some(detail.clone());
            detail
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

        let computer_model = if let Some(ref cached) = self.cached_computer_model {
            cached.clone()
        } else {
            let m = collect_computer_model();
            self.cached_computer_model = Some(m.clone());
            m
        };
        // Reuse cached internal storage topology when available to avoid redundant PowerShell spawns.
        let storage_drives = if let Some((_, ref cached)) = self.storage_cache {
            if !cached.is_empty() {
                cached
                    .iter()
                    .map(|d| {
                        json!({
                            "model": d.model,
                            "kind": d.kind,
                            "size_bytes": d.total_bytes,
                            "interface": d.interface,
                        })
                    })
                    .collect()
            } else {
                collect_storage_drives()
            }
        } else {
            collect_storage_drives()
        };
        let monitors = collect_monitors();
        let gpu_model = self
            .last_gpu
            .as_ref()
            .map(|g| g.name.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(collect_gpu_model);

        HardwareInventory {
            mac_addresses,
            computer_model,
            cpu_model,
            gpu_model,
            ram_detail,
            storage_drives,
            monitors,
        }
    }

    /// Collect optional OS GPS / Wi-Fi Location Services coordinates (100% free built-in OS APIs).
    /// Runs infrequently (every 30 min) so CPU and battery usage stay near zero.
    pub fn collect_location(&self) -> Option<DeviceLocation> {
        collect_os_location()
    }

    fn sample_battery(&mut self) -> BatterySample {
        const TTL: Duration = Duration::from_secs(60);
        if let Some((at, ref cached)) = self.battery_cache {
            if at.elapsed() < TTL {
                return cached.clone();
            }
        }
        #[cfg(windows)]
        let sample = self.read_windows_battery_native();
        #[cfg(not(windows))]
        let sample = read_battery();
        self.battery_cache = Some((Instant::now(), sample.clone()));
        sample
    }

    fn sample_storage_health(&mut self) -> Vec<StorageDriveTelemetry> {
        // Both platforms now use native zero-PowerShell APIs (Win32 PDH + GetDiskFreeSpaceExW on Windows,
        // sysfs + /proc/diskstats on Linux), so 15s refresh costs < 1ms and ~0 RAM.
        const TTL: Duration = Duration::from_secs(15);

        if let Some((at, ref cached)) = self.storage_cache {
            if at.elapsed() < TTL {
                return cached.clone();
            }
        }
        let drives = self.collect_internal_storage_health();
        self.storage_cache = Some((Instant::now(), drives.clone()));
        drives
    }

    #[cfg(windows)]
    fn collect_internal_storage_health(&mut self) -> Vec<StorageDriveTelemetry> {
        // 1) Static internal disk topology & drive-letter mounts: probe ONCE at startup + every 30m (skip during gaming!).
        const TOPO_TTL: Duration = Duration::from_secs(1800);
        let need_topo = match &self.win_static_drives {
            None => true,
            Some((at, _)) => at.elapsed() >= TOPO_TTL && !self.is_gaming_active(),
        };
        if need_topo {
            let fresh = probe_windows_static_drives();
            self.win_static_drives = Some((Instant::now(), fresh));
        }
        let static_drives = self
            .win_static_drives
            .as_ref()
            .map(|(_, v)| v.clone())
            .unwrap_or_default();
        if static_drives.is_empty() {
            return Vec::new();
        }

        // 2) Live per-disk Read/Write/Busy via native in-process Win32 PDH (zero PowerShell!)
        if !self.win_disk_pdh_attempted {
            self.win_disk_pdh_attempted = true;
            self.win_disk_pdh = win_disk_pdh::DiskPdhQuery::open();
        }
        let perf_map = self
            .win_disk_pdh
            .as_mut()
            .map(|q| q.sample())
            .unwrap_or_default();

        // 3) Native Win32 SMART thermal/lifespan IOCTLs (every 120s; skipped while gaming so SSD queues never stall!)
        const SMART_TTL: Duration = Duration::from_secs(120);
        let gaming = self.is_gaming_active();

        let mut out = Vec::with_capacity(static_drives.len());
        for sd in static_drives {
            // Live volume used/total via native Win32 GetDiskFreeSpaceExW (< 0.05 ms, zero PowerShell!)
            let mut vol_total = 0u64;
            let mut vol_used = 0u64;
            for m in &sd.mounts {
                if let Some((used, total)) = win_disk_pdh::volume_space(m) {
                    vol_total = vol_total.saturating_add(total);
                    vol_used = vol_used.saturating_add(used);
                }
            }
            let usage_pct = if vol_total > 0 {
                Some(round1((vol_used as f64 * 100.0) / vol_total as f64))
            } else {
                None
            };

            let smart = if let Some((at, ref cached)) = self.win_smart_cache.get(&sd.id) {
                if at.elapsed() < SMART_TTL || gaming {
                    cached.clone()
                } else {
                    let is_nvme = sd.interface.eq_ignore_ascii_case("nvme")
                        || sd.kind.to_ascii_lowercase().contains("nvme");
                    let fresh = crate::smart::read_windows_drive_smart(&sd.id, is_nvme);
                    self.win_smart_cache
                        .insert(sd.id.clone(), (Instant::now(), fresh.clone()));
                    fresh
                }
            } else if !gaming {
                let is_nvme = sd.interface.eq_ignore_ascii_case("nvme")
                    || sd.kind.to_ascii_lowercase().contains("nvme");
                let fresh = crate::smart::read_windows_drive_smart(&sd.id, is_nvme);
                self.win_smart_cache
                    .insert(sd.id.clone(), (Instant::now(), fresh.clone()));
                fresh
            } else {
                crate::smart::DriveSmart::default()
            };

            let health_status = match smart.health_status {
                Some(hs)
                    if sd.health_status.is_empty()
                        || sd.health_status.eq_ignore_ascii_case("unknown")
                        || hs != "Healthy" =>
                {
                    hs
                }
                _ => sd.health_status.clone(),
            };

            let (read_bps, write_bps, busy_pct) = perf_map
                .get(&sd.id)
                .map(|&(r, w, b)| (Some(round1(r)), Some(round1(w)), Some(round1(b))))
                .unwrap_or((None, None, None));

            out.push(StorageDriveTelemetry {
                id: sd.id,
                model: sd.model,
                kind: sd.kind,
                interface: sd.interface,
                mounts: sd.mounts,
                total_bytes: sd.total_bytes,
                used_bytes: vol_used,
                volume_total_bytes: vol_total,
                usage_pct,
                temp_c: smart.temp_c.map(round1),
                lifespan_pct: smart.lifespan_pct.map(round1),
                health_status,
                power_on_hours: smart.power_on_hours,
                io_errors: smart.io_errors,
                read_bps,
                write_bps,
                busy_pct,
            });
        }
        out
    }

    #[cfg(target_os = "linux")]
    fn collect_internal_storage_health(&mut self) -> Vec<StorageDriveTelemetry> {
        let mut drives = Vec::new();
        let Ok(entries) = std::fs::read_dir("/sys/block") else {
            return drives;
        };
        let diskstats = read_linux_diskstats_map();
        let now = Instant::now();

        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("loop")
                || name.starts_with("ram")
                || name.starts_with("zram")
                || name.starts_with("dm-")
                || name.starts_with("sr")
                || name.starts_with("md")
            {
                continue;
            }
            let dir = entry.path();
            // Exclude removable or USB-attached external drives
            let removable = std::fs::read_to_string(dir.join("removable"))
                .unwrap_or_default()
                .trim()
                .to_string();
            if removable == "1" {
                continue;
            }
            if let Ok(canon) = std::fs::canonicalize(&dir) {
                let s = canon.to_string_lossy().to_ascii_lowercase();
                if s.contains("/usb") {
                    continue;
                }
            }
            let sectors: u64 = std::fs::read_to_string(dir.join("size"))
                .ok()
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(0);
            if sectors == 0 {
                continue;
            }
            let total_bytes = sectors.saturating_mul(512);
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
            let interface = if name.starts_with("nvme") {
                "NVMe"
            } else {
                "SATA"
            };
            let model = std::fs::read_to_string(dir.join("device/model"))
                .unwrap_or_default()
                .trim()
                .to_string();

            // Per-drive usage across mounted filesystems matching /dev/<name>*
            let dev_prefix = format!("/dev/{name}");
            let mut mounts = Vec::new();
            let mut vol_total = 0u64;
            let mut vol_used = 0u64;
            for d in self.disks.iter() {
                let dev_name = d.name().to_string_lossy();
                let matches = dev_name == dev_prefix
                    || dev_name.starts_with(&format!("{dev_prefix}p"))
                    || (dev_name.starts_with(&dev_prefix)
                        && dev_name
                            .as_bytes()
                            .get(dev_prefix.len())
                            .map(|b| b.is_ascii_digit())
                            .unwrap_or(false));
                if matches {
                    vol_total = vol_total.saturating_add(d.total_space());
                    vol_used = vol_used
                        .saturating_add(d.total_space().saturating_sub(d.available_space()));
                    let mp = d.mount_point().to_string_lossy().to_string();
                    if !mp.is_empty() && !mounts.contains(&mp) {
                        mounts.push(mp);
                    }
                }
            }
            let usage_pct = if vol_total > 0 {
                Some(round1((vol_used as f64 / vol_total as f64) * 100.0))
            } else {
                None
            };

            // Per-drive throughput & busy %
            let (read_bps, write_bps, busy_pct) = if let Some(&(r_sec, w_sec, io_ms)) =
                diskstats.get(&name)
            {
                let res = if let Some((pr, pw, pio, at)) = self.prev_drive_io.get(&name) {
                    let secs = at.elapsed().as_secs_f64().max(0.001);
                    let r = r_sec.saturating_sub(*pr).saturating_mul(512) as f64 / secs;
                    let w = w_sec.saturating_sub(*pw).saturating_mul(512) as f64 / secs;
                    let busy = ((io_ms.saturating_sub(*pio) as f64 / (secs * 1000.0)) * 100.0)
                        .clamp(0.0, 100.0);
                    (Some(round1(r)), Some(round1(w)), Some(round1(busy)))
                } else {
                    (Some(0.0), Some(0.0), Some(0.0))
                };
                self.prev_drive_io.insert(name.clone(), (r_sec, w_sec, io_ms, now));
                res
            } else {
                (None, None, None)
            };

            // Native kernel hwmon temp (NVMe & SATA drivetemp)
            let hwmon_temp = read_linux_drive_hwmon_temp(&dir);

            // Optional SMART lifespan/hours (cached 10 minutes)
            let smart = self.linux_drive_smart(&name);
            let temp_c = hwmon_temp.or(smart.temp_c).map(round1);
            let health_status = if !smart.health_status.is_empty() {
                smart.health_status
            } else if let Some(lp) = smart.lifespan_pct {
                if lp <= 10.0 {
                    "Unhealthy".into()
                } else if lp <= 25.0 {
                    "Warning".into()
                } else {
                    "Healthy".into()
                }
            } else {
                "Healthy".into()
            };

            drives.push(StorageDriveTelemetry {
                id: name.clone(),
                model: if model.is_empty() { name } else { model },
                kind: kind.into(),
                interface: interface.into(),
                mounts,
                total_bytes,
                used_bytes: vol_used,
                volume_total_bytes: vol_total,
                usage_pct,
                temp_c,
                lifespan_pct: smart.lifespan_pct.map(round1),
                health_status,
                power_on_hours: smart.power_on_hours,
                io_errors: smart.io_errors,
                read_bps,
                write_bps,
                busy_pct,
            });
        }
        drives.sort_by(|a, b| a.id.cmp(&b.id));
        drives
    }

    #[cfg(target_os = "linux")]
    fn linux_drive_smart(&mut self, dev_name: &str) -> LinuxSmartInfo {
        const TTL: Duration = Duration::from_secs(60);
        if let Some((at, info)) = self.linux_smart_cache.get(dev_name) {
            if at.elapsed() < TTL {
                return info.clone();
            }
        }
        let info = probe_linux_smart(dev_name);
        self.linux_smart_cache
            .insert(dev_name.to_string(), (Instant::now(), info.clone()));
        info
    }

    #[cfg(not(any(target_os = "linux", windows)))]
    fn collect_internal_storage_health(&mut self) -> Vec<StorageDriveTelemetry> {
        Vec::new()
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
impl Collector {
    /// Native Win32 `GetSystemPowerStatus` battery reader (< 0.01 ms, zero RAM, zero PowerShell on desktops!).
    /// Only queries static laptop battery design health / cycle count once every 6 hours if a physical battery exists.
    fn read_windows_battery_native(&mut self) -> BatterySample {
        #[repr(C)]
        struct SystemPowerStatus {
            ac_line_status: u8,
            battery_flag: u8,
            battery_life_percent: u8,
            system_status_flag: u8,
            battery_life_time: u32,
            battery_full_life_time: u32,
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GetSystemPowerStatus(lp_system_power_status: *mut SystemPowerStatus) -> i32;
        }

        let mut st = SystemPowerStatus {
            ac_line_status: 255,
            battery_flag: 128,
            battery_life_percent: 255,
            system_status_flag: 0,
            battery_life_time: u32::MAX,
            battery_full_life_time: u32::MAX,
        };
        if unsafe { GetSystemPowerStatus(&mut st) } == 0 {
            return BatterySample::default();
        }
        // Bit 7 (128) = No system battery (desktop PC / server) -> return immediately with ZERO PowerShell!
        if (st.battery_flag & 128) != 0 || st.battery_flag == 255 {
            return BatterySample::default();
        }
        let pct = if st.battery_life_percent <= 100 {
            Some(st.battery_life_percent as f64)
        } else {
            None
        };
        let state = if (st.battery_flag & 8) != 0 {
            Some("charging".to_string())
        } else if st.ac_line_status == 1 {
            Some(if st.battery_life_percent >= 99 { "full" } else { "ac" }.to_string())
        } else if st.ac_line_status == 0 {
            Some("discharging".to_string())
        } else {
            None
        };

        // Laptop only: query static design capacity & cycle count at most once every 6 hours
        const STATIC_TTL: Duration = Duration::from_secs(6 * 3600);
        let (health_pct, cycles) = if let Some((at, h, c)) = self.win_battery_static {
            if at.elapsed() < STATIC_TTL {
                (h, c)
            } else {
                let (h2, c2) = query_windows_laptop_battery_health();
                self.win_battery_static = Some((Instant::now(), h2, c2));
                (h2, c2)
            }
        } else {
            let (h2, c2) = query_windows_laptop_battery_health();
            self.win_battery_static = Some((Instant::now(), h2, c2));
            (h2, c2)
        };

        BatterySample {
            pct,
            health_pct,
            cycles,
            state,
        }
    }
}

#[cfg(windows)]
fn query_windows_laptop_battery_health() -> (Option<f64>, Option<i32>) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = r#"
$static = Get-CimInstance -Namespace root/wmi -ClassName BatteryStaticData -ErrorAction SilentlyContinue | Select-Object -First 1
$full = Get-CimInstance -Namespace root/wmi -ClassName BatteryFullChargedCapacity -ErrorAction SilentlyContinue | Select-Object -First 1
$cyc = Get-CimInstance -Namespace root/wmi -ClassName BatteryCycleCount -ErrorAction SilentlyContinue | Select-Object -First 1
$health = $null
if ($static -and $full -and $static.DesignedCapacity -gt 0) {
  $health = [math]::Round(($full.FullChargedCapacity / $static.DesignedCapacity) * 100, 1)
}
@{ health_pct = $health; cycles = ($cyc.CycleCount) } | ConvertTo-Json -Compress
"#;
    let Ok(out) = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    else {
        return (None, None);
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let Ok(v) = serde_json::from_str::<Value>(text.trim()) else {
        return (None, None);
    };
    let health_pct = v
        .get("health_pct")
        .and_then(|x| x.as_f64())
        .map(|h| h.clamp(0.0, 100.0));
    let cycles = v
        .get("cycles")
        .and_then(|x| x.as_i64())
        .map(|c| c as i32)
        .filter(|&c| c > 0);
    (health_pct, cycles)
}

#[cfg(windows)]
fn probe_windows_static_drives() -> Vec<WinStaticDrive> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // Static motherboard-attached disk topology ONLY (excludes USB/SD/Virtual; NEVER calls Get-StorageReliabilityCounter).
    let script = r#"
$ErrorActionPreference = 'SilentlyContinue'
$excluded = @('USB','SD','MMC','FileBackedVirtual','Virtual','Unknown','Spaces','0','7','12','13','14','15','16')
$disks = @(Get-PhysicalDisk 2>$null | Where-Object {
  $bt = "$($_.BusType)"
  $bt -and ($excluded -notcontains $bt) -and ($bt -notmatch 'USB|Virtual|SD|MMC')
})
$out = @()
foreach ($d in $disks) {
  $id = "$($d.DeviceId)"
  $bt = "$($d.BusType)"
  if ($bt -eq '17') { $bt = 'NVMe' }
  elseif ($bt -eq '11') { $bt = 'SATA' }
  elseif ($bt -eq '8') { $bt = 'RAID' }
  elseif ($bt -eq '10') { $bt = 'SAS' }
  $mt = "$($d.MediaType)"
  $kind = if ($bt -eq 'NVMe') { 'M.2 NVMe' } elseif ($mt -eq 'SSD' -or $mt -eq '4') { 'SSD' } elseif ($mt -eq 'HDD' -or $mt -eq '3') { 'HDD' } else { 'Drive' }
  $mounts = @()
  try {
    $vols = @(Get-Disk -Number ([int]$id) 2>$null | Get-Partition 2>$null | Get-Volume 2>$null)
    foreach ($v in $vols) {
      if ($v.DriveLetter) {
        $dl = "$($v.DriveLetter):"
        if ($mounts -notcontains $dl) { $mounts += $dl }
      }
    }
  } catch {}
  $out += @{
    id = $id
    model = "$($d.FriendlyName)".Trim()
    kind = $kind
    interface = $bt
    mounts = $mounts
    total_bytes = [int64]$d.Size
    health_status = "$($d.HealthStatus)"
  }
}
$out | ConvertTo-Json -Compress -Depth 3
"#;
    let Ok(out) = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let parsed: Vec<Value> = match serde_json::from_str::<Value>(text.trim()) {
        Ok(Value::Array(arr)) => arr,
        Ok(obj @ Value::Object(_)) => vec![obj],
        _ => Vec::new(),
    };
    parsed
        .into_iter()
        .filter_map(|v| {
            let id = v.get("id")?.as_str()?.trim().to_string();
            if id.is_empty() {
                return None;
            }
            let model = v
                .get("model")
                .and_then(|x| x.as_str())
                .unwrap_or("Internal Drive")
                .trim()
                .to_string();
            let kind = v
                .get("kind")
                .and_then(|x| x.as_str())
                .unwrap_or("Drive")
                .to_string();
            let interface = v
                .get("interface")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            let mounts = v
                .get("mounts")
                .and_then(|x| x.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|m| m.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let total_bytes = v.get("total_bytes").and_then(|x| x.as_u64()).unwrap_or(0);
            let health_status = v
                .get("health_status")
                .and_then(|x| x.as_str())
                .unwrap_or("Healthy")
                .to_string();
            Some(WinStaticDrive {
                id,
                model,
                kind,
                interface,
                mounts,
                total_bytes,
                health_status,
            })
        })
        .collect()
}

#[cfg(windows)]
mod win_disk_pdh {
    use std::collections::HashMap;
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

    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(
            lp_directory_name: *const u16,
            lp_free_bytes_available_to_caller: *mut u64,
            lp_total_number_of_bytes: *mut u64,
            lp_total_number_of_free_bytes: *mut u64,
        ) -> i32;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Native Win32 `GetDiskFreeSpaceExW` volume usage (`(used_bytes, total_bytes)`).
    pub fn volume_space(drive_letter: &str) -> Option<(u64, u64)> {
        let trimmed = drive_letter.trim();
        if trimmed.is_empty() {
            return None;
        }
        let path = if trimmed.ends_with('\\') {
            trimmed.to_string()
        } else {
            format!("{trimmed}\\")
        };
        let wide = to_wide(&path);
        let mut avail: u64 = 0;
        let mut total: u64 = 0;
        let mut free: u64 = 0;
        let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, &mut free) };
        if ok != 0 && total > 0 {
            Some((total.saturating_sub(free), total))
        } else {
            None
        }
    }

    unsafe fn wide_ptr_to_string(ptr: *mut u16) -> String {
        if ptr.is_null() {
            return String::new();
        }
        let mut len = 0usize;
        while *ptr.add(len) != 0 && len < 256 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
    }

    fn read_array(counter: *mut c_void) -> Vec<(String, f64)> {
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
        if rc != PDH_MORE_DATA || buf_size == 0 || item_count == 0 || buf_size > 2 * 1024 * 1024 {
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

    pub struct DiskPdhQuery {
        query: *mut c_void,
        read_c: *mut c_void,
        write_c: *mut c_void,
        busy_c: *mut c_void,
    }

    unsafe impl Send for DiskPdhQuery {}

    impl Drop for DiskPdhQuery {
        fn drop(&mut self) {
            if !self.query.is_null() {
                unsafe {
                    PdhCloseQuery(self.query);
                }
            }
        }
    }

    impl DiskPdhQuery {
        pub fn open() -> Option<Self> {
            let mut query: *mut c_void = std::ptr::null_mut();
            if unsafe { PdhOpenQueryW(std::ptr::null(), 0, &mut query) } != 0 || query.is_null() {
                return None;
            }
            let mut read_c: *mut c_void = std::ptr::null_mut();
            let mut write_c: *mut c_void = std::ptr::null_mut();
            let mut busy_c: *mut c_void = std::ptr::null_mut();
            let p_r = to_wide(r"\PhysicalDisk(*)\Disk Read Bytes/sec");
            let p_w = to_wide(r"\PhysicalDisk(*)\Disk Write Bytes/sec");
            let p_b = to_wide(r"\PhysicalDisk(*)\% Disk Time");
            unsafe {
                let _ = PdhAddEnglishCounterW(query, p_r.as_ptr(), 0, &mut read_c);
                let _ = PdhAddEnglishCounterW(query, p_w.as_ptr(), 0, &mut write_c);
                let _ = PdhAddEnglishCounterW(query, p_b.as_ptr(), 0, &mut busy_c);
                let _ = PdhCollectQueryData(query);
            }
            Some(Self {
                query,
                read_c,
                write_c,
                busy_c,
            })
        }

        /// Returns map of physical disk index ("0", "1", ...) -> (read_bps, write_bps, busy_pct).
        pub fn sample(&mut self) -> HashMap<String, (f64, f64, f64)> {
            let mut map: HashMap<String, (f64, f64, f64)> = HashMap::new();
            if unsafe { PdhCollectQueryData(self.query) } != 0 {
                return map;
            }
            let disk_id = |name: &str| -> Option<String> {
                let tok = name.split_whitespace().next()?;
                if tok.bytes().all(|b| b.is_ascii_digit()) {
                    Some(tok.to_string())
                } else {
                    None
                }
            };
            for (n, v) in read_array(self.read_c) {
                if let Some(id) = disk_id(&n) {
                    map.entry(id).or_insert((0.0, 0.0, 0.0)).0 = v.max(0.0);
                }
            }
            for (n, v) in read_array(self.write_c) {
                if let Some(id) = disk_id(&n) {
                    map.entry(id).or_insert((0.0, 0.0, 0.0)).1 = v.max(0.0);
                }
            }
            for (n, v) in read_array(self.busy_c) {
                if let Some(id) = disk_id(&n) {
                    map.entry(id).or_insert((0.0, 0.0, 0.0)).2 = v.clamp(0.0, 100.0);
                }
            }
            map
        }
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

// ---------------------------------------------------------------------------
// Computer / Motherboard Model Auto-Detection (for Tool 3 Inventory)
// ---------------------------------------------------------------------------

fn clean_model_token(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.len() < 2 {
        return None;
    }
    let low = s.to_ascii_lowercase();
    const PLACEHOLDERS: &[&str] = &[
        "system product name",
        "system manufacturer",
        "system version",
        "to be filled by o.e.m.",
        "to be filled by oem",
        "default string",
        "not specified",
        "not available",
        "not applicable",
        "none",
        "n/a",
        "unknown",
        "sku",
        "oem",
        "invalid",
        "desktop",
        "chassis",
        "baseboard",
        "base board",
        "type1productconfigid",
        "00000000",
    ];
    if PLACEHOLDERS.iter().any(|p| low == *p) || low.contains("to be filled by o.e.m") {
        return None;
    }
    Some(s.to_string())
}

fn normalize_vendor(raw: &str) -> Option<String> {
    let s = clean_model_token(raw)?;
    let low = s.to_ascii_lowercase();
    let short = if low.contains("asustek") || low == "asus" {
        "ASUS"
    } else if low.contains("micro-star") || low == "msi" {
        "MSI"
    } else if low.contains("gigabyte") {
        "Gigabyte"
    } else if low.contains("asrock") {
        "ASRock"
    } else if low.contains("dell") {
        "Dell"
    } else if low.contains("lenovo") {
        "Lenovo"
    } else if low.contains("hewlett-packard") || low == "hp" || low.starts_with("hp ") {
        "HP"
    } else if low.contains("acer") {
        "Acer"
    } else if low.contains("apple") {
        "Apple"
    } else if low.contains("microsoft") {
        "Microsoft"
    } else if low.contains("supermicro") {
        "Supermicro"
    } else if low.contains("intel") {
        "Intel"
    } else if low.contains("framework") {
        "Framework"
    } else if low.contains("razer") {
        "Razer"
    } else if low.contains("samsung") {
        "Samsung"
    } else if low.contains("toshiba") || low.contains("dynabook") {
        "Dynabook"
    } else if low.contains("fujitsu") {
        "Fujitsu"
    } else if low.contains("huawei") {
        "Huawei"
    } else if low.contains("vmware") {
        "VMware"
    } else if low.contains("qemu") {
        "QEMU"
    } else {
        return Some(s);
    };
    Some(short.to_string())
}

fn format_computer_model(
    sys_vendor: Option<&str>,
    sys_model: Option<&str>,
    sys_version: Option<&str>,
    board_vendor: Option<&str>,
    board_model: Option<&str>,
) -> Option<String> {
    let sv = sys_vendor.and_then(normalize_vendor);
    let sm = sys_model.and_then(clean_model_token);
    let sver = sys_version.and_then(clean_model_token);

    // Lenovo laptops/desktops put the human model ("ThinkPad T14 Gen 3") in product_version
    // while product_name is an opaque SKU ("21AH001CUS").
    let best_sys_model = match (sv.as_deref(), sm.as_deref(), sver.as_deref()) {
        (Some("Lenovo"), _, Some(ver))
            if ver.to_ascii_lowercase().starts_with("think")
                || ver.to_ascii_lowercase().starts_with("idea")
                || ver.to_ascii_lowercase().starts_with("yoga")
                || ver.to_ascii_lowercase().starts_with("legion") =>
        {
            Some(ver.to_string())
        }
        (_, Some(m), _) => Some(m.to_string()),
        _ => None,
    };

    let combine = |vendor: Option<String>, model: String| -> String {
        match vendor {
            Some(v) => {
                let vl = v.to_ascii_lowercase();
                let ml = model.to_ascii_lowercase();
                if ml == vl || ml.starts_with(&format!("{vl} ")) || ml.starts_with(&format!("{vl}-")) {
                    model
                } else {
                    format!("{v} {model}")
                }
            }
            None => model,
        }
    };

    let bv = board_vendor.and_then(normalize_vendor);
    let bm = board_model.and_then(clean_model_token);

    // MSI custom boards often put cryptic "MS-7D75" in ComputerSystem.Model while BaseBoard.Product
    // has the real name like "MAG B650 TOMAHAWK WIFI (MS-7D75)".
    if let (Some(m), Some(b)) = (best_sys_model.as_deref(), bm.as_deref()) {
        if m.to_ascii_uppercase().starts_with("MS-") && b.len() > m.len() {
            return Some(combine(bv.or(sv), b.to_string()));
        }
    }

    if let Some(m) = best_sys_model {
        return Some(combine(sv, m));
    }

    // Custom-built desktop fallback: use motherboard vendor + board product name
    if let Some(b) = bm {
        return Some(combine(bv.or(sv), b));
    }

    None
}

#[cfg(windows)]
fn collect_computer_model() -> Option<String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = r#"
$ErrorActionPreference = 'SilentlyContinue'
$cs = Get-CimInstance Win32_ComputerSystem | Select-Object -First 1
$csp = Get-CimInstance Win32_ComputerSystemProduct | Select-Object -First 1
$bb = Get-CimInstance Win32_BaseBoard | Select-Object -First 1
@{
  sv = if ($cs) { "$($cs.Manufacturer)" } else { '' }
  sm = if ($cs) { "$($cs.Model)" } else { '' }
  sver = if ($csp) { "$($csp.Version)" } else { '' }
  bv = if ($bb) { "$($bb.Manufacturer)" } else { '' }
  bm = if ($bb) { "$($bb.Product)" } else { '' }
} | ConvertTo-Json -Compress
"#;
    let out = std::process::Command::new("powershell.exe")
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
    let text = String::from_utf8_lossy(&out.stdout);
    let v: Value = serde_json::from_str(text.trim()).ok()?;
    format_computer_model(
        v.get("sv").and_then(|x| x.as_str()),
        v.get("sm").and_then(|x| x.as_str()),
        v.get("sver").and_then(|x| x.as_str()),
        v.get("bv").and_then(|x| x.as_str()),
        v.get("bm").and_then(|x| x.as_str()),
    )
}

#[cfg(target_os = "linux")]
fn collect_computer_model() -> Option<String> {
    let read = |p: &str| std::fs::read_to_string(p).ok();
    let sv = read("/sys/class/dmi/id/sys_vendor");
    let sm = read("/sys/class/dmi/id/product_name");
    let sver = read("/sys/class/dmi/id/product_version");
    let bv = read("/sys/class/dmi/id/board_vendor");
    let bm = read("/sys/class/dmi/id/board_name");
    format_computer_model(
        sv.as_deref(),
        sm.as_deref(),
        sver.as_deref(),
        bv.as_deref(),
        bm.as_deref(),
    )
}

#[cfg(not(any(target_os = "linux", windows)))]
fn collect_computer_model() -> Option<String> {
    None
}

// ---------------------------------------------------------------------------
// Free OS GPS / Wi-Fi Location Services (Windows GeoCoordinateWatcher / Linux gpsd & geoclue)
// ---------------------------------------------------------------------------

#[cfg(windows)]
fn collect_os_location() -> Option<DeviceLocation> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = r#"
try {
  Add-Type -AssemblyName System.Device -ErrorAction Stop
  $w = New-Object System.Device.Location.GeoCoordinateWatcher([System.Device.Location.GeoPositionAccuracy]::Default)
  $w.Start($false)
  for ($i = 0; $i -lt 32; $i++) {
    if (-not $w.Position.Location.IsUnknown) { break }
    if ($w.Permission -eq [System.Device.Location.GeoPositionPermission]::Denied) { break }
    Start-Sleep -Milliseconds 250
  }
  $loc = $w.Position.Location
  $w.Stop()
  if (-not $loc.IsUnknown) {
    $acc = if ([double]::IsNaN($loc.HorizontalAccuracy)) { $null } else { [math]::Round($loc.HorizontalAccuracy, 1) }
    @{ lat = [math]::Round($loc.Latitude, 6); lng = [math]::Round($loc.Longitude, 6); accuracy_m = $acc; source = 'gps' } | ConvertTo-Json -Compress
  }
} catch {}
"#;
    let out = std::process::Command::new("powershell.exe")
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
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let v: Value = serde_json::from_str(text.trim()).ok()?;
    let lat = v.get("lat")?.as_f64()?;
    let lng = v.get("lng")?.as_f64()?;
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lng) {
        return None;
    }
    Some(DeviceLocation {
        lat,
        lng,
        accuracy_m: v.get("accuracy_m").and_then(|x| x.as_f64()),
        source: "gps".into(),
        label: None,
    })
}

#[cfg(target_os = "linux")]
fn collect_os_location() -> Option<DeviceLocation> {
    // 1) Hardware GPS receiver via gpsd (`gpspipe -w -n 5`) if installed
    if let Ok(out) = std::process::Command::new("gpspipe")
        .args(["-w", "-n", "5"])
        .output()
    {
        if out.status.success() {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                if let Ok(v) = serde_json::from_str::<Value>(line) {
                    if v.get("class").and_then(|c| c.as_str()) == Some("TPV") {
                        if let (Some(lat), Some(lng)) = (
                            v.get("lat").and_then(|x| x.as_f64()),
                            v.get("lon").and_then(|x| x.as_f64()),
                        ) {
                            let acc = v
                                .get("epx")
                                .and_then(|x| x.as_f64())
                                .or_else(|| v.get("epy").and_then(|x| x.as_f64()));
                            return Some(DeviceLocation {
                                lat,
                                lng,
                                accuracy_m: acc,
                                source: "gps".into(),
                                label: None,
                            });
                        }
                    }
                }
            }
        }
    }

    // 2) GeoClue2 (`where-am-i -t 4`) if present on Linux laptops
    for bin in [
        "/usr/libexec/geoclue-2.0/demos/where-am-i",
        "/usr/lib/geoclue-2.0/demos/where-am-i",
        "where-am-i",
    ] {
        if let Ok(out) = std::process::Command::new(bin).args(["-t", "4"]).output() {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                let mut lat = None;
                let mut lng = None;
                let mut acc = None;
                for line in text.lines() {
                    let l = line.trim();
                    if let Some(rest) = l.strip_prefix("Latitude:") {
                        lat = rest.trim().trim_end_matches('°').parse::<f64>().ok();
                    } else if let Some(rest) = l.strip_prefix("Longitude:") {
                        lng = rest.trim().trim_end_matches('°').parse::<f64>().ok();
                    } else if let Some(rest) = l.strip_prefix("Accuracy:") {
                        acc = rest
                            .split_whitespace()
                            .next()
                            .and_then(|n| n.parse::<f64>().ok());
                    }
                }
                if let (Some(lat), Some(lng)) = (lat, lng) {
                    return Some(DeviceLocation {
                        lat,
                        lng,
                        accuracy_m: acc,
                        source: "gps".into(),
                        label: None,
                    });
                }
            }
        }
    }

    None
}

#[cfg(not(any(target_os = "linux", windows)))]
fn collect_os_location() -> Option<DeviceLocation> {
    None
}

/// Free WAN public-IP geolocation fallback run on the endpoint itself ONLY when OS GPS/Wi-Fi
/// location is unavailable. Queries the device's real Internet egress IP (never its LAN IP).
pub async fn collect_wan_ip_location() -> Option<DeviceLocation> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .user_agent(format!("openendpoint-agent/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .ok()?;

    if let Ok(res) = client.get("https://ipwho.is/").send().await {
        if res.status().is_success() {
            if let Ok(v) = res.json::<Value>().await {
                if v.get("success").and_then(|s| s.as_bool()) == Some(true) {
                    if let (Some(lat), Some(lng)) = (
                        v.get("latitude").and_then(|x| x.as_f64()),
                        v.get("longitude").and_then(|x| x.as_f64()),
                    ) {
                        if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lng) {
                            let parts: Vec<&str> = [
                                v.get("city").and_then(|x| x.as_str()).unwrap_or(""),
                                v.get("region").and_then(|x| x.as_str()).unwrap_or(""),
                                v.get("country").and_then(|x| x.as_str()).unwrap_or(""),
                            ]
                            .into_iter()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .collect();
                            return Some(DeviceLocation {
                                lat,
                                lng,
                                accuracy_m: Some(5000.0),
                                source: "ip".into(),
                                label: (!parts.is_empty()).then(|| parts.join(", ")),
                            });
                        }
                    }
                }
            }
        }
    }

    if let Ok(res) = client.get("https://freeipapi.com/api/json").send().await {
        if res.status().is_success() {
            if let Ok(v) = res.json::<Value>().await {
                if let (Some(lat), Some(lng)) = (
                    v.get("latitude").and_then(|x| x.as_f64()),
                    v.get("longitude").and_then(|x| x.as_f64()),
                ) {
                    if (lat != 0.0 || lng != 0.0)
                        && (-90.0..=90.0).contains(&lat)
                        && (-180.0..=180.0).contains(&lng)
                    {
                        let parts: Vec<&str> = [
                            v.get("cityName").and_then(|x| x.as_str()).unwrap_or(""),
                            v.get("regionName").and_then(|x| x.as_str()).unwrap_or(""),
                            v.get("countryName").and_then(|x| x.as_str()).unwrap_or(""),
                        ]
                        .into_iter()
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && *s != "-")
                        .collect();
                        return Some(DeviceLocation {
                            lat,
                            lng,
                            accuracy_m: Some(5000.0),
                            source: "ip".into(),
                            label: (!parts.is_empty()).then(|| parts.join(", ")),
                        });
                    }
                }
            }
        }
    }

    None
}

// ---------------------------------------------------------------------------
// Stable Hardware Identity (SMBIOS BIOS UUID -> Board/BIOS Serial -> Physical MAC -> Machine ID)
// Survives Windows/Linux OS reinstalls, disk wipes, agent reinstalls, and hostname renames.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct HardwareIdentity {
    pub hardware_id: Option<String>,
    pub serial_number: Option<String>,
    pub physical_macs: Vec<String>,
}

fn is_valid_hw_token(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.len() < 4 {
        return None;
    }
    let low = s.to_ascii_lowercase();
    const INVALID: &[&str] = &[
        "00000000-0000-0000-0000-000000000000",
        "ffffffff-ffff-ffff-ffff-ffffffffffff",
        "03000200-0400-0500-0006-000700080009",
        "to be filled by o.e.m.",
        "default string",
        "system serial number",
        "chassis serial number",
        "base board serial number",
        "not specified",
        "not available",
        "none",
        "n/a",
        "invalid",
        "unknown",
        "oem",
    ];
    if INVALID.iter().any(|bad| low == *bad) {
        return None;
    }
    if s.chars().all(|c| c == '0' || c == '-' || c == 'f' || c == 'F') {
        return None;
    }
    Some(s.to_string())
}

fn hash_hw_id(kind: &str, value: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(kind.as_bytes());
    h.update(b":");
    h.update(value.trim().to_ascii_uppercase().as_bytes());
    let digest = hex::encode(h.finalize());
    format!("oe_hw_{}", &digest[..24])
}

pub fn collect_physical_macs() -> Vec<String> {
    let networks = Networks::new_with_refreshed_list();
    let mut macs = Vec::new();
    for (name, data) in networks.iter() {
        let n = name.to_ascii_lowercase();
        if n == "lo"
            || n.starts_with("docker")
            || n.starts_with("veth")
            || n.starts_with("br-")
            || n.starts_with("virbr")
            || n.starts_with("tun")
            || n.starts_with("tap")
            || n.starts_with("wg")
            || n.contains("vmware")
            || n.contains("virtual")
            || n.contains("hyper-v")
            || n.contains("vethernet")
            || n.contains("loopback")
            || n.contains("tailscale")
            || n.contains("zerotier")
        {
            continue;
        }
        let mac = data.mac_address().to_string().to_ascii_uppercase();
        if mac.is_empty() || mac == "00:00:00:00:00:00" {
            continue;
        }
        if !macs.contains(&mac) {
            macs.push(mac);
        }
    }
    macs.sort();
    macs
}

#[cfg(windows)]
fn read_dmi_ids() -> (Option<String>, Option<String>, Option<String>) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = r#"
$prod = Get-CimInstance Win32_ComputerSystemProduct -ErrorAction SilentlyContinue | Select-Object -First 1
$bios = Get-CimInstance Win32_BIOS -ErrorAction SilentlyContinue | Select-Object -First 1
$board = Get-CimInstance Win32_BaseBoard -ErrorAction SilentlyContinue | Select-Object -First 1
@{ uuid = "$($prod.UUID)"; bios_serial = "$($bios.SerialNumber)"; board_serial = "$($board.SerialNumber)" } | ConvertTo-Json -Compress
"#;
    let Ok(out) = std::process::Command::new("powershell.exe")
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
    else {
        return (None, None, None);
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let Ok(v) = serde_json::from_str::<Value>(text.trim()) else {
        return (None, None, None);
    };
    let uuid = v.get("uuid").and_then(|x| x.as_str()).and_then(is_valid_hw_token);
    let bios = v
        .get("bios_serial")
        .and_then(|x| x.as_str())
        .and_then(is_valid_hw_token);
    let board = v
        .get("board_serial")
        .and_then(|x| x.as_str())
        .and_then(is_valid_hw_token);
    (uuid, bios, board)
}

#[cfg(target_os = "linux")]
fn read_dmi_ids() -> (Option<String>, Option<String>, Option<String>) {
    let read_clean = |p: &str| {
        std::fs::read_to_string(p)
            .ok()
            .and_then(|s| is_valid_hw_token(&s))
    };
    let uuid = read_clean("/sys/class/dmi/id/product_uuid");
    let serial = read_clean("/sys/class/dmi/id/product_serial");
    let board = read_clean("/sys/class/dmi/id/board_serial")
        .or_else(|| read_clean("/etc/machine-id"))
        .or_else(|| read_clean("/var/lib/dbus/machine-id"));
    (uuid, serial, board)
}

#[cfg(not(any(target_os = "linux", windows)))]
fn read_dmi_ids() -> (Option<String>, Option<String>, Option<String>) {
    (None, None, None)
}

pub fn collect_hardware_identity() -> HardwareIdentity {
    let (uuid, bios_serial, board_serial) = read_dmi_ids();
    let physical_macs = collect_physical_macs();
    let serial_number = bios_serial.clone().or_else(|| board_serial.clone());

    let hardware_id = if let Some(u) = uuid {
        Some(hash_hw_id("uuid", &u))
    } else if let Some(s) = serial_number.as_ref() {
        Some(hash_hw_id("serial", s))
    } else if !physical_macs.is_empty() {
        Some(hash_hw_id("mac", &physical_macs.join(",")))
    } else {
        None
    };

    HardwareIdentity {
        hardware_id,
        serial_number,
        physical_macs,
    }
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}
fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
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
        || label.contains("tccd")
        || label.contains("ccd")
        || label.contains("k10temp")
        || label.contains("zenpower")
        || label.contains("peci")
        || label.contains("cputin")
        || label.contains("soc")
}

fn is_acpi_zone_label(label: &str) -> bool {
    label.contains("acpi") || label.contains("thermal") || label.contains("tz0")
}

fn component_temps(components: &Components) -> (Option<f64>, Option<f64>) {
    let mut cpu: Option<f64> = None;
    let mut acpi: Option<f64> = None;
    let mut gpu: Option<f64> = None;
    for component in components.iter() {
        let Some(t) = component.temperature().map(|t| t as f64) else {
            continue;
        };
        if !(t > 5.0 && t < 135.0) {
            continue;
        }
        let label = component.label().to_ascii_lowercase();
        if is_gpu_label(&label) {
            gpu = Some(gpu.map_or(t, |v: f64| v.max(t)));
        } else if is_cpu_label(&label) {
            cpu = Some(cpu.map_or(t, |v: f64| v.max(t)));
        } else if is_acpi_zone_label(&label) {
            acpi = Some(acpi.map_or(t, |v: f64| v.max(t)));
        }
    }
    (cpu.or(acpi), gpu)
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
            || driver.contains("dell_smm")
            || driver.contains("thinkpad")
            || driver.contains("asus-ec-sensors")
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
        const TTL: Duration = Duration::from_secs(300);
        if let Some((at, value)) = self.wmi_temp {
            if at.elapsed() < TTL || self.is_gaming_active() {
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
    // Multi-tier Windows CPU temperature probe (zero kernel drivers required in our agent):
    // 1) LibreHardwareMonitor WMI (exact die temp on Ryzen 7000/9000 & Intel 12th-15th gen)
    // 2) OpenHardwareMonitor WMI
    // 3) HWiNFO64 Virtual Sensor Bus registry (if enabled)
    // 4) Win32_PerfFormattedData_Counters_ThermalZoneInformation (HighPrecisionTemperature)
    // 5) MSAcpi_ThermalZoneTemperature (scans all zones, picking highest valid reading)
    // 6) Win32_TemperatureProbe (Dell/HP/Lenovo enterprise workstations & servers)
    let script = r#"
$ErrorActionPreference = 'SilentlyContinue'
function Emit($c) {
  if ($null -ne $c -and $c -gt 10 -and $c -lt 125) {
    Write-Output ([math]::Round([double]$c, 1))
    exit 0
  }
}

# 1 & 2: LibreHardwareMonitor / OpenHardwareMonitor WMI
foreach ($ns in @('root/LibreHardwareMonitor', 'root/OpenHardwareMonitor')) {
  $sensors = @(Get-CimInstance -Namespace $ns -ClassName Sensor -Filter "SensorType='Temperature'" 2>$null)
  if ($sensors.Count -gt 0) {
    $pick = $sensors | Where-Object { $_.Name -match 'CPU Package|Core \(Tctl/Tdie\)|Tctl|Tdie|Core Max|Core Average|CPU Core|CCD1' } | Select-Object -First 1
    if (-not $pick) { $pick = $sensors | Where-Object { $_.Identifier -match 'cpu' } | Select-Object -First 1 }
    if ($pick -and $pick.Value) { Emit $pick.Value }
  }
}

# 3: HWiNFO64 Virtual Sensor Bus & AIDA64 SensorValues (scan HKEY_USERS\* too since agent runs as SYSTEM)
$hwPaths = @('HKCU:\Software\HWiNFO64\VSB', 'HKLM:\Software\HWiNFO64\VSB')
if (Test-Path 'Registry::HKEY_USERS') {
  Get-ChildItem 'Registry::HKEY_USERS' 2>$null | ForEach-Object {
    $hwPaths += "$($_.PSPath)\Software\HWiNFO64\VSB"
  }
}
foreach ($regPath in $hwPaths) {
  if (Test-Path $regPath) {
    $props = Get-ItemProperty $regPath 2>$null
    if ($props) {
      foreach ($p in $props.PSObject.Properties) {
        if ($p.Name -match '^Label(\d+)$' -and $p.Value -match 'CPU \(Tctl/Tdie\)|CPU Package|Core Temperatures|CPU Die|CPU$') {
          $idx = $Matches[1]
          $raw = $props."ValueRaw$idx"
          if ($raw) { Emit ([double]$raw) }
        }
      }
    }
  }
}

$aidaPaths = @('HKCU:\Software\FinalWire\AIDA64\SensorValues')
if (Test-Path 'Registry::HKEY_USERS') {
  Get-ChildItem 'Registry::HKEY_USERS' 2>$null | ForEach-Object {
    $aidaPaths += "$($_.PSPath)\Software\FinalWire\AIDA64\SensorValues"
  }
}
foreach ($ap in $aidaPaths) {
  if (Test-Path $ap) {
    $props = Get-ItemProperty $ap 2>$null
    if ($props) {
      foreach ($k in @('Value.TCPUDIO', 'Value.TCPUPKG', 'Value.TCPU')) {
        if ($props.$k) { Emit ([double]$props.$k) }
      }
    }
  }
}

# 4: PerfFormattedData & PerfRawData ThermalZoneInformation (often works on Win10/11 when MSAcpi fails)
foreach ($cls in @('Win32_PerfFormattedData_Counters_ThermalZoneInformation', 'Win32_PerfRawData_Counters_ThermalZoneInformation')) {
  $tz = @(Get-CimInstance -ClassName $cls 2>$null)
  $best = $null
  foreach ($z in $tz) {
    $c = $null
    if ($z.HighPrecisionTemperature -and $z.HighPrecisionTemperature -gt 2800) {
      $c = ($z.HighPrecisionTemperature / 10.0) - 273.15
    } elseif ($z.Temperature -and $z.Temperature -gt 280) {
      $c = $z.Temperature - 273.15
    }
    if ($c -gt 10 -and $c -lt 125 -and ($null -eq $best -or $c -gt $best)) { $best = $c }
  }
  if ($null -ne $best) { Emit $best }
}

# 5: MSAcpi_ThermalZoneTemperature (scan all zones, ignore dummy 0 / 27.8C if higher real zone exists)
$acpi = @(Get-CimInstance -Namespace root/wmi -ClassName MSAcpi_ThermalZoneTemperature 2>$null)
$best = $null
foreach ($a in $acpi) {
  if ($a.CurrentTemperature -and $a.CurrentTemperature -gt 2800) {
    $c = ($a.CurrentTemperature / 10.0) - 273.15
    if ($c -gt 10 -and $c -lt 125 -and ($null -eq $best -or $c -gt $best)) { $best = $c }
  }
}
if ($null -ne $best) { Emit $best }

# 6: Win32_TemperatureProbe (OEM enterprise boards)
$probes = @(Get-CimInstance -ClassName Win32_TemperatureProbe 2>$null)
foreach ($p in $probes) {
  if ($p.CurrentReading) {
    $c = [double]$p.CurrentReading / 10.0
    if ($c -gt 10 -and $c -lt 125) { Emit $c }
  }
}
"#;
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
    let celsius: f64 = text.lines().next()?.trim().replace(',', ".").parse().ok()?;
    if celsius > 10.0 && celsius < 125.0 {
        Some(celsius)
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
fn read_linux_diskstats_map() -> HashMap<String, (u64, u64, u64)> {
    let mut map = HashMap::new();
    let Ok(content) = std::fs::read_to_string("/proc/diskstats") else {
        return map;
    };
    for line in content.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 13 {
            continue;
        }
        if let (Ok(r), Ok(w), Ok(io_ms)) = (
            parts[5].parse::<u64>(),
            parts[9].parse::<u64>(),
            parts[12].parse::<u64>(),
        ) {
            map.insert(parts[2].to_string(), (r, w, io_ms));
        }
    }
    map
}

#[cfg(target_os = "linux")]
fn read_linux_drive_hwmon_temp(block_dir: &std::path::Path) -> Option<f64> {
    let mut candidates = vec![
        block_dir.join("device/hwmon"),
        block_dir.join("device/device/hwmon"),
    ];
    if let Some(name) = block_dir.file_name().and_then(|n| n.to_str()) {
        if name.starts_with("nvme") {
            let ctrl = name
                .find('n')
                .and_then(|pos| name[pos + 1..].find('n').map(|p2| &name[..pos + 1 + p2]))
                .unwrap_or(name);
            candidates.push(std::path::PathBuf::from(format!("/sys/class/nvme/{ctrl}/hwmon")));
        }
    }
    for dir in candidates {
        let Ok(hwmons) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in hwmons.flatten() {
            if let Some(t) = read_millideg(&entry.path().join("temp1_input")) {
                if t > 5.0 && t < 115.0 {
                    return Some(t);
                }
            }
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn probe_linux_smart(dev_name: &str) -> LinuxSmartInfo {
    // 1) Pure-Rust native kernel IOCTL (NVME_IOCTL_ADMIN_CMD / SG_IO ATA PASS-THROUGH) — works with zero smartctl!
    let native = crate::smart::read_linux_drive_smart_native(dev_name);
    let mut out_info = LinuxSmartInfo {
        temp_c: native.temp_c,
        lifespan_pct: native.lifespan_pct,
        health_status: native.health_status.unwrap_or_default(),
        power_on_hours: native.power_on_hours,
        io_errors: native.io_errors,
    };
    if out_info.temp_c.is_some() && out_info.lifespan_pct.is_some() {
        return out_info;
    }

    // 2) Fallback: smartctl -A -H -j if installed (handles RAID / HBA / SAS controllers)
    let dev_path = format!("/dev/{dev_name}");
    if let Ok(out) = std::process::Command::new("smartctl")
        .args(["-A", "-H", "-j", &dev_path])
        .output()
    {
        if let Ok(v) = serde_json::from_slice::<Value>(&out.stdout) {
            let passed = v
                .pointer("/smart_status/passed")
                .and_then(|x| x.as_bool());
            let temp_c = v
                .pointer("/temperature/current")
                .and_then(|x| x.as_f64())
                .filter(|t| *t > 5.0 && *t < 115.0);
            let poh = v.pointer("/power_on_time/hours").and_then(|x| x.as_u64());
            let pct_used = v
                .pointer("/nvme_smart_health_information_log/percentage_used")
                .and_then(|x| x.as_f64());
            let media_errs = v
                .pointer("/nvme_smart_health_information_log/media_errors")
                .and_then(|x| x.as_u64());
            let mut lifespan_pct = pct_used.map(|u| (100.0 - u).clamp(0.0, 100.0));
            let mut hdd_bad_sectors: Option<u64> = None;
            if lifespan_pct.is_none() {
                if let Some(attrs) = v
                    .pointer("/ata_smart_attributes/table")
                    .and_then(|x| x.as_array())
                {
                    let mut active_bad = 0u64;
                    let mut realloc = 0u64;
                    let mut realloc_norm: Option<f64> = None;
                    let mut saw_bad_attr = false;
                    for attr in attrs {
                        let id = attr.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
                        if matches!(id, 231 | 233 | 202 | 177 | 169 | 230) {
                            if let Some(val) = attr.get("value").and_then(|x| x.as_f64()) {
                                if (0.0..=100.0).contains(&val) {
                                    lifespan_pct = Some(val);
                                    break;
                                }
                            }
                        }
                        if id == 5 {
                            saw_bad_attr = true;
                            realloc = attr.pointer("/raw/value").and_then(|x| x.as_u64()).unwrap_or(0);
                            if let Some(v) = attr.get("value").and_then(|x| x.as_f64()) {
                                if (1.0..=100.0).contains(&v) {
                                    realloc_norm = Some(v);
                                }
                            }
                        } else if matches!(id, 197 | 198) {
                            saw_bad_attr = true;
                            let raw = attr.pointer("/raw/value").and_then(|x| x.as_u64()).unwrap_or(0);
                            if raw != 0xFFFF {
                                active_bad = active_bad.saturating_add(raw);
                            }
                        }
                    }
                    if saw_bad_attr {
                        hdd_bad_sectors = Some(active_bad);
                        if lifespan_pct.is_none() {
                            let spare = if realloc == 0 {
                                100.0
                            } else {
                                realloc_norm.unwrap_or_else(|| (100.0 - (realloc as f64 * 0.5)).max(25.0))
                            };
                            let pen = if active_bad == 0 {
                                0.0
                            } else if active_bad <= 5 {
                                active_bad as f64 * 4.0
                            } else {
                                20.0 + ((active_bad - 5).min(75) as f64)
                            };
                            lifespan_pct = Some((spare - pen).clamp(5.0, 100.0));
                        }
                    }
                }
            }
            let _ = &hdd_bad_sectors;
            let health_status = match passed {
                Some(true) => "Healthy".into(),
                Some(false) => "Unhealthy".into(),
                None => String::new(),
            };
            if out_info.temp_c.is_none() {
                out_info.temp_c = temp_c;
            }
            if out_info.lifespan_pct.is_none() {
                out_info.lifespan_pct = lifespan_pct;
            }
            if out_info.health_status.is_empty() {
                out_info.health_status = health_status;
            }
            if out_info.power_on_hours.is_none() {
                out_info.power_on_hours = poh;
            }
            if out_info.io_errors.is_none() {
                out_info.io_errors = media_errs.or(hdd_bad_sectors);
            }
        }
    }
    out_info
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

#[cfg(test)]
mod model_tests {
    use super::*;

    #[test]
    fn formats_branded_and_custom_models() {
        assert_eq!(
            format_computer_model(Some("Dell Inc."), Some("OptiPlex 7010"), None, None, None).as_deref(),
            Some("Dell OptiPlex 7010")
        );
        assert_eq!(
            format_computer_model(Some("HP"), Some("HP ProBook 450 G9"), None, None, None).as_deref(),
            Some("HP ProBook 450 G9")
        );
        assert_eq!(
            format_computer_model(Some("LENOVO"), Some("21AH001CUS"), Some("ThinkPad T14 Gen 3"), None, None).as_deref(),
            Some("Lenovo ThinkPad T14 Gen 3")
        );
        assert_eq!(
            format_computer_model(
                Some("System manufacturer"),
                Some("System Product Name"),
                Some("To be filled by O.E.M."),
                Some("ASUSTeK COMPUTER INC."),
                Some("ROG STRIX B650E-F GAMING WIFI"),
            )
            .as_deref(),
            Some("ASUS ROG STRIX B650E-F GAMING WIFI")
        );
        assert_eq!(
            format_computer_model(
                Some("Micro-Star International Co., Ltd."),
                Some("MS-7D75"),
                None,
                Some("Micro-Star International Co., Ltd."),
                Some("MAG B650 TOMAHAWK WIFI (MS-7D75)"),
            )
            .as_deref(),
            Some("MSI MAG B650 TOMAHAWK WIFI (MS-7D75)")
        );
    }

    #[test]
    fn formats_ram_manufacturer_type_and_speed() {
        let dimms = vec![
            RamModuleInfo {
                size_bytes: 16 * 1024 * 1024 * 1024,
                manufacturer: Some("029E".into()),
                part_number: Some("CMK32GX5M2B6000C36".into()),
                ddr_type: Some("DDR5".into()),
                speed_mts: Some(6000),
            },
            RamModuleInfo {
                size_bytes: 16 * 1024 * 1024 * 1024,
                manufacturer: Some("029E".into()),
                part_number: Some("CMK32GX5M2B6000C36".into()),
                ddr_type: Some("DDR5".into()),
                speed_mts: Some(6000),
            },
        ];
        assert_eq!(
            format_ram_detail(32 * 1024 * 1024 * 1024, &dimms).as_deref(),
            Some("32 GB DDR5-6000 · Corsair (2×16GB)")
        );
        assert_eq!(
            normalize_ram_manufacturer("80AD000080AD").as_deref(),
            Some("SK Hynix")
        );
        assert_eq!(
            normalize_ram_manufacturer("019800000000").as_deref(),
            Some("Kingston")
        );
    }
}

// ---------------------------------------------------------------------------
// RAM Manufacturer, DDR Type & Speed Detection (SMBIOS Type 17 / Win32_PhysicalMemory)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct RamModuleInfo {
    size_bytes: u64,
    manufacturer: Option<String>,
    part_number: Option<String>,
    ddr_type: Option<String>,
    speed_mts: Option<u32>,
}

fn normalize_ram_manufacturer(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let low = trimmed.to_ascii_lowercase();
    const IGNORE: &[&str] = &[
        "unknown",
        "undefined",
        "none",
        "n/a",
        "not specified",
        "no dimm",
        "empty",
        "manufacturer",
        "to be filled by o.e.m.",
        "default string",
        "0000",
        "ffff",
        "00000000",
    ];
    if IGNORE.iter().any(|bad| low == *bad) || low.chars().all(|c| c == '0' || c == 'f' || c == 'x') {
        return None;
    }
    // Common JEDEC 2-byte/4-byte hex manufacturer codes seen in SMBIOS Type 17 & WMI
    let hex_clean = low.trim_start_matches("0x");
    let jedec = if hex_clean.starts_with("029e") || hex_clean == "29e" || low.contains("corsair") {
        Some("Corsair")
    } else if hex_clean.starts_with("0198") || hex_clean.starts_with("8098") || low.contains("kingston") {
        Some("Kingston")
    } else if hex_clean.starts_with("80ad") || hex_clean.starts_with("00ad") || low.contains("hynix") {
        Some("SK Hynix")
    } else if hex_clean.starts_with("80ce") || hex_clean.starts_with("00ce") || low.contains("samsung") {
        Some("Samsung")
    } else if hex_clean.starts_with("859b") || hex_clean.starts_with("059b") || low.contains("crucial") {
        Some("Crucial")
    } else if hex_clean.starts_with("802c") || hex_clean.starts_with("002c") || low.contains("micron") {
        Some("Micron")
    } else if hex_clean.starts_with("04cd") || hex_clean.starts_with("84cd") || low.contains("g.skill") || low.contains("gskill") {
        Some("G.Skill")
    } else if hex_clean.starts_with("04cb") || low.contains("adata") {
        Some("ADATA")
    } else if hex_clean.starts_with("04ef") || low.contains("team") {
        Some("TeamGroup")
    } else if hex_clean.starts_with("8502") || low.contains("patriot") {
        Some("Patriot")
    } else if hex_clean.starts_with("014f") || low.contains("transcend") {
        Some("Transcend")
    } else if hex_clean.starts_with("017a") || low.contains("apacer") {
        Some("Apacer")
    } else if hex_clean.starts_with("02fe") || low.contains("elpida") {
        Some("Elpida")
    } else if hex_clean.starts_with("01ba") || low.contains("pny") {
        Some("PNY")
    } else if hex_clean.starts_with("830b") || low.contains("nanya") {
        Some("Nanya")
    } else if hex_clean.starts_with("06c1") || low.contains("lexar") {
        Some("Lexar")
    } else if hex_clean.starts_with("09fe") || low.contains("klevv") {
        Some("KLEVV")
    } else if low.contains("dell") {
        Some("Dell")
    } else if low.contains("hp") || low.contains("hewlett") {
        Some("HP")
    } else if low.contains("lenovo") {
        Some("Lenovo")
    } else if low.contains("apple") {
        Some("Apple")
    } else {
        None
    };
    if let Some(brand) = jedec {
        return Some(brand.to_string());
    }
    // Skip opaque hex-only strings that weren't in our JEDEC table
    if trimmed.len() >= 4 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(trimmed.to_string())
}

fn smbios_ddr_type(code: u16) -> Option<&'static str> {
    match code {
        20 => Some("DDR"),
        21 => Some("DDR2"),
        24 => Some("DDR3"),
        26 => Some("DDR4"),
        27 => Some("LPDDR"),
        28 => Some("LPDDR2"),
        29 => Some("LPDDR3"),
        30 => Some("LPDDR4"),
        34 => Some("DDR5"),
        35 => Some("LPDDR5"),
        _ => None,
    }
}

fn format_ram_detail(mem_total: u64, modules: &[RamModuleInfo]) -> Option<String> {
    let dimm_total: u64 = modules.iter().map(|m| m.size_bytes).sum();
    let total = if dimm_total > 0 { dimm_total } else { mem_total };
    if total == 0 {
        return None;
    }
    let total_gb = (total as f64 / (1024.0 * 1024.0 * 1024.0)).round() as u64;
    let mut headline = format!("{total_gb} GB");

    if modules.is_empty() {
        return Some(headline);
    }

    let ddr = modules.iter().find_map(|m| m.ddr_type.as_deref());
    let speed = modules.iter().filter_map(|m| m.speed_mts).filter(|&s| s >= 400 && s <= 20000).max();
    match (ddr, speed) {
        (Some(t), Some(s)) => headline.push_str(&format!(" {t}-{s}")),
        (Some(t), None) => headline.push_str(&format!(" {t}")),
        (None, Some(s)) => headline.push_str(&format!(" {s} MT/s")),
        (None, None) => {}
    }

    let mut brands: Vec<String> = Vec::new();
    for m in modules {
        let vendor = m
            .manufacturer
            .as_deref()
            .and_then(normalize_ram_manufacturer)
            .or_else(|| {
                m.part_number
                    .as_deref()
                    .and_then(|p| {
                        let p = p.trim();
                        if p.len() >= 4 && !p.eq_ignore_ascii_case("unknown") && !p.eq_ignore_ascii_case("not specified") {
                            Some(p.to_string())
                        } else {
                            None
                        }
                    })
            });
        if let Some(v) = vendor {
            if !brands.iter().any(|b| b.eq_ignore_ascii_case(&v)) {
                brands.push(v);
            }
        }
    }

    let mut suffix_parts = Vec::new();
    if !brands.is_empty() {
        suffix_parts.push(brands.join(" / "));
    }
    if modules.len() >= 2 {
        let first_sz = modules[0].size_bytes;
        if first_sz > 0 && modules.iter().all(|m| m.size_bytes == first_sz) {
            let stick_gb = (first_sz as f64 / (1024.0 * 1024.0 * 1024.0)).round() as u64;
            if stick_gb > 0 {
                suffix_parts.push(format!("({}×{}GB)", modules.len(), stick_gb));
            }
        }
    }

    if !suffix_parts.is_empty() {
        headline.push_str(" · ");
        headline.push_str(&suffix_parts.join(" "));
    }
    Some(headline)
}

fn collect_ram_detail(mem_total: u64) -> Option<String> {
    let modules = probe_ram_modules();
    format_ram_detail(mem_total, &modules)
}

#[cfg(windows)]
fn probe_ram_modules() -> Vec<RamModuleInfo> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = r#"
$ErrorActionPreference = 'SilentlyContinue'
$mems = @(Get-CimInstance Win32_PhysicalMemory | Where-Object { $_.Capacity -gt 0 })
$out = @()
foreach ($m in $mems) {
  $spd = if ($m.ConfiguredClockSpeed -and $m.ConfiguredClockSpeed -gt 0) { [int]$m.ConfiguredClockSpeed } elseif ($m.Speed) { [int]$m.Speed } else { $null }
  $out += @{
    size = [int64]$m.Capacity
    mfr = "$($m.Manufacturer)".Trim()
    part = "$($m.PartNumber)".Trim()
    stype = [int]$m.SMBIOSMemoryType
    speed = $spd
  }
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
    let parsed: Vec<Value> = match serde_json::from_str::<Value>(text.trim()) {
        Ok(Value::Array(a)) => a,
        Ok(obj @ Value::Object(_)) => vec![obj],
        _ => Vec::new(),
    };
    parsed
        .into_iter()
        .filter_map(|v| {
            let size = v.get("size").and_then(|x| x.as_u64()).unwrap_or(0);
            if size == 0 {
                return None;
            }
            let mfr = v.get("mfr").and_then(|x| x.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            let part = v.get("part").and_then(|x| x.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            let stype = v.get("stype").and_then(|x| x.as_u64()).unwrap_or(0) as u16;
            let speed = v.get("speed").and_then(|x| x.as_u64()).map(|s| s as u32);
            Some(RamModuleInfo {
                size_bytes: size,
                manufacturer: mfr,
                part_number: part,
                ddr_type: smbios_ddr_type(stype).map(str::to_string),
                speed_mts: speed,
            })
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn probe_ram_modules() -> Vec<RamModuleInfo> {
    // 1) Pure-Rust native SMBIOS Type 17 parser from /sys/firmware/dmi/tables/DMI (zero external tools!)
    if let Ok(bytes) = std::fs::read("/sys/firmware/dmi/tables/DMI") {
        let mods = parse_smbios_type17(&bytes);
        if !mods.is_empty() {
            return mods;
        }
    }
    // 2) Fallback: dmidecode -t memory if installed
    if let Ok(out) = std::process::Command::new("dmidecode")
        .args(["-t", "memory"])
        .output()
    {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            let mut mods = Vec::new();
            let mut cur_size: u64 = 0;
            let mut cur_mfr: Option<String> = None;
            let mut cur_part: Option<String> = None;
            let mut cur_type: Option<String> = None;
            let mut cur_speed: Option<u32> = None;
            let mut in_dev = false;

            let flush = |mods: &mut Vec<RamModuleInfo>,
                         sz: &mut u64,
                         mfr: &mut Option<String>,
                         part: &mut Option<String>,
                         ty: &mut Option<String>,
                         spd: &mut Option<u32>| {
                if *sz > 0 {
                    mods.push(RamModuleInfo {
                        size_bytes: *sz,
                        manufacturer: mfr.take(),
                        part_number: part.take(),
                        ddr_type: ty.take(),
                        speed_mts: spd.take(),
                    });
                }
                *sz = 0;
                *mfr = None;
                *part = None;
                *ty = None;
                *spd = None;
            };

            for line in text.lines() {
                let l = line.trim();
                if l.starts_with("Memory Device") {
                    flush(&mut mods, &mut cur_size, &mut cur_mfr, &mut cur_part, &mut cur_type, &mut cur_speed);
                    in_dev = true;
                    continue;
                }
                if !in_dev {
                    continue;
                }
                if let Some(rest) = l.strip_prefix("Size:") {
                    let parts: Vec<&str> = rest.trim().split_whitespace().collect();
                    if parts.len() >= 2 {
                        if let Ok(n) = parts[0].parse::<u64>() {
                            cur_size = match parts[1].to_ascii_uppercase().as_str() {
                                "GB" => n * 1024 * 1024 * 1024,
                                "MB" => n * 1024 * 1024,
                                _ => 0,
                            };
                        }
                    }
                } else if let Some(rest) = l.strip_prefix("Manufacturer:") {
                    cur_mfr = Some(rest.trim().to_string());
                } else if let Some(rest) = l.strip_prefix("Part Number:") {
                    cur_part = Some(rest.trim().to_string());
                } else if let Some(rest) = l.strip_prefix("Type:") {
                    let t = rest.trim();
                    if t.starts_with("DDR") || t.starts_with("LPDDR") {
                        cur_type = Some(t.to_string());
                    }
                } else if let Some(rest) = l.strip_prefix("Configured Memory Speed:")
                    .or_else(|| l.strip_prefix("Speed:"))
                {
                    if cur_speed.is_none() {
                        if let Some(num) = rest.trim().split_whitespace().next() {
                            if let Ok(v) = num.parse::<u32>() {
                                cur_speed = Some(v);
                            }
                        }
                    }
                }
            }
            flush(&mut mods, &mut cur_size, &mut cur_mfr, &mut cur_part, &mut cur_type, &mut cur_speed);
            if !mods.is_empty() {
                return mods;
            }
        }
    }
    Vec::new()
}

#[cfg(target_os = "linux")]
fn parse_smbios_type17(buf: &[u8]) -> Vec<RamModuleInfo> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 4 <= buf.len() {
        let rec_type = buf[pos];
        let rec_len = buf[pos + 1] as usize;
        if rec_len < 4 || pos + rec_len > buf.len() {
            break;
        }
        // Locate end of double-NUL string table following the formatted section
        let mut s_pos = pos + rec_len;
        let mut strings: Vec<String> = Vec::new();
        while s_pos < buf.len() {
            if buf[s_pos] == 0 {
                s_pos += 1;
                if strings.is_empty() && s_pos < buf.len() && buf[s_pos] == 0 {
                    s_pos += 1;
                }
                break;
            }
            let start = s_pos;
            while s_pos < buf.len() && buf[s_pos] != 0 {
                s_pos += 1;
            }
            strings.push(String::from_utf8_lossy(&buf[start..s_pos]).trim().to_string());
            if s_pos < buf.len() {
                s_pos += 1; // skip single NUL
            }
            if s_pos < buf.len() && buf[s_pos] == 0 {
                s_pos += 1; // terminating NUL
                break;
            }
        }

        if rec_type == 17 && rec_len >= 27 {
            let size_raw = u16::from_le_bytes([buf[pos + 0x0C], buf[pos + 0x0D]]);
            let size_bytes: u64 = if size_raw == 0 || size_raw == 0xFFFF {
                0
            } else if size_raw == 0x7FFF && rec_len >= 0x20 {
                let ext_mb = u32::from_le_bytes([
                    buf[pos + 0x1C],
                    buf[pos + 0x1D],
                    buf[pos + 0x1E],
                    buf[pos + 0x1F],
                ]) & 0x7FFF_FFFF;
                (ext_mb as u64) * 1024 * 1024
            } else if (size_raw & 0x8000) != 0 {
                ((size_raw & 0x7FFF) as u64) * 1024
            } else {
                (size_raw as u64) * 1024 * 1024
            };

            if size_bytes > 0 {
                let mem_type = buf[pos + 0x12] as u16;
                let speed = u16::from_le_bytes([buf[pos + 0x15], buf[pos + 0x16]]) as u32;
                let cfg_speed = if rec_len >= 0x22 {
                    u16::from_le_bytes([buf[pos + 0x20], buf[pos + 0x21]]) as u32
                } else {
                    0
                };
                let get_str = |idx: u8| -> Option<String> {
                    if idx == 0 {
                        None
                    } else {
                        strings.get((idx - 1) as usize).cloned().filter(|s| !s.is_empty())
                    }
                };
                let mfr = get_str(buf[pos + 0x17]);
                let part = if rec_len >= 0x1B { get_str(buf[pos + 0x1A]) } else { None };
                let eff_speed = if cfg_speed > 0 && cfg_speed != 0xFFFF {
                    Some(cfg_speed)
                } else if speed > 0 && speed != 0xFFFF {
                    Some(speed)
                } else {
                    None
                };
                out.push(RamModuleInfo {
                    size_bytes,
                    manufacturer: mfr,
                    part_number: part,
                    ddr_type: smbios_ddr_type(mem_type).map(str::to_string),
                    speed_mts: eff_speed,
                });
            }
        }
        if rec_type == 127 {
            break;
        }
        pos = s_pos;
    }
    out
}

#[cfg(not(any(windows, target_os = "linux")))]
fn probe_ram_modules() -> Vec<RamModuleInfo> {
    Vec::new()
}
