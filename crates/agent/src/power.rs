use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Samples Intel/AMD RAPL package energy counters on Linux.
pub struct CpuPowerSampler {
    paths: Vec<(PathBuf, f64)>,
    prev: HashMap<PathBuf, (f64, Instant)>,
    last: Option<f64>,
}

impl CpuPowerSampler {
    pub fn new() -> Self {
        let mut paths = Vec::new();
        #[cfg(target_os = "linux")]
        {
            if let Ok(entries) = std::fs::read_dir("/sys/class/powercap") {
                for entry in entries.flatten() {
                    let path = entry.path();
                    let name = entry.file_name().to_string_lossy().to_string();
                    // Package zones look like intel-rapl:0 / intel-rapl:1 and have
                    // a `name` of "package-N". Sub-zones contain two colons.
                    if name.matches(':').count() != 1 {
                        continue;
                    }
                    let energy = path.join("energy_uj");
                    if !energy.exists() {
                        continue;
                    }
                    let zone_name = std::fs::read_to_string(path.join("name"))
                        .unwrap_or_default()
                        .trim()
                        .to_ascii_lowercase();
                    if !zone_name.contains("package") {
                        continue;
                    }
                    let max = std::fs::read_to_string(path.join("max_energy_range_uj"))
                        .ok()
                        .and_then(|s| s.trim().parse::<f64>().ok())
                        .unwrap_or(0.0);
                    paths.push((energy, max));
                }
            }
        }
        Self {
            paths,
            prev: HashMap::new(),
            last: None,
        }
    }

    pub fn sample(&mut self) -> Option<f64> {
        if self.paths.is_empty() {
            return None;
        }
        let now = Instant::now();
        let mut total = 0.0;
        let mut measured = 0usize;
        for (path, max) in &self.paths {
            let Ok(raw) = std::fs::read_to_string(path) else {
                continue;
            };
            let Ok(value) = raw.trim().parse::<f64>() else {
                continue;
            };
            match self.prev.get(path) {
                Some((old, at)) => {
                    let elapsed = now.duration_since(*at).as_secs_f64();
                    if elapsed < 0.2 {
                        continue;
                    }
                    let mut delta = value - old;
                    if delta < 0.0 {
                        if *max > 0.0 {
                            delta = *max - old + value;
                        } else {
                            continue;
                        }
                    }
                    total += delta / 1_000_000.0 / elapsed;
                    measured += 1;
                    self.prev.insert(path.clone(), (value, now));
                }
                None => {
                    self.prev.insert(path.clone(), (value, now));
                }
            }
        }
        if measured > 0 {
            self.last = Some(total.max(0.0));
        }
        self.last
    }
}

impl Default for CpuPowerSampler {
    fn default() -> Self {
        Self::new()
    }
}

/// Read a millidegree-Celsius hwmon/thermal file.
pub fn read_millideg(path: &Path) -> Option<f64> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| s.trim().parse::<f64>().ok())
        .map(|v| v / 1000.0)
        .filter(|v| *v > -20.0 && *v < 150.0)
}

/// Read a microWatt power file.
pub fn read_microwatts(path: &Path) -> Option<f64> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| s.trim().parse::<f64>().ok())
        .map(|v| v / 1_000_000.0)
        .filter(|v| *v >= 0.0 && *v < 5000.0)
}
