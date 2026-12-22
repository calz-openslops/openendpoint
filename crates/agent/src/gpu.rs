use std::process::Command;

#[derive(Debug, Clone, Default)]
pub struct GpuSample {
    pub name: String,
    pub pct: Option<f64>,
    pub temp_c: Option<f64>,
    pub power_w: Option<f64>,
}

pub struct GpuSampler {
    nvidia_available: Option<bool>,
    amd_available: Option<bool>,
}

impl GpuSampler {
    pub fn new() -> Self {
        Self {
            nvidia_available: None,
            amd_available: None,
        }
    }

    pub fn sample(&mut self) -> Option<GpuSample> {
        if self.nvidia_available != Some(false) {
            if let Some(sample) = nvidia_sample() {
                self.nvidia_available = Some(true);
                return Some(sample);
            }
            self.nvidia_available = Some(false);
        }
        #[cfg(target_os = "linux")]
        {
            if self.amd_available != Some(false) {
                if let Some(sample) = amd_sample() {
                    self.amd_available = Some(true);
                    return Some(sample);
                }
                self.amd_available = Some(false);
            }
        }
        None
    }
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

fn nvidia_sample() -> Option<GpuSample> {
    let out = command_output(
        "nvidia-smi",
        &[
            "--query-gpu=name,utilization.gpu,temperature.gpu,power.draw",
            "--format=csv,noheader,nounits",
        ],
    )?;
    let mut name = Vec::new();
    let mut pct = Vec::new();
    let mut temp = Vec::new();
    let mut power = Vec::new();
    for line in out.lines().filter(|l| !l.trim().is_empty()) {
        let parts: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
        if parts.len() < 4 {
            continue;
        }
        name.push(parts[0].to_string());
        pct.push(parts[1].parse::<f64>().ok());
        temp.push(parts[2].parse::<f64>().ok());
        power.push(parts[3].parse::<f64>().ok());
    }
    if name.is_empty() {
        return None;
    }
    Some(GpuSample {
        name: name.join(" + "),
        pct: mean_opt(&pct),
        temp_c: max_opt(&temp),
        power_w: sum_opt(&power),
    })
}

fn mean_opt(values: &[Option<f64>]) -> Option<f64> {
    let valid: Vec<f64> = values.iter().flatten().copied().collect();
    if valid.is_empty() {
        None
    } else {
        Some(valid.iter().sum::<f64>() / valid.len() as f64)
    }
}

fn max_opt(values: &[Option<f64>]) -> Option<f64> {
    values.iter().flatten().copied().fold(None, |acc, v| {
        Some(acc.map(|a: f64| a.max(v)).unwrap_or(v))
    })
}

fn sum_opt(values: &[Option<f64>]) -> Option<f64> {
    let valid: Vec<f64> = values.iter().flatten().copied().collect();
    if valid.is_empty() {
        None
    } else {
        Some(valid.iter().sum())
    }
}

#[cfg(target_os = "linux")]
fn amd_sample() -> Option<GpuSample> {
    let entries = std::fs::read_dir("/sys/class/drm").ok()?;
    let mut names = Vec::new();
    let mut pcts = Vec::new();
    let mut temps = Vec::new();
    let mut powers = Vec::new();
    for entry in entries.flatten() {
        let file_name = entry.file_name().to_string_lossy().to_string();
        if !file_name.starts_with("card") || file_name.contains('-') {
            continue;
        }
        let device = entry.path().join("device");
        let pct = std::fs::read_to_string(device.join("gpu_busy_percent"))
            .ok()
            .and_then(|s| s.trim().parse::<f64>().ok());
        let mut temp = None;
        let mut power = None;
        if let Ok(hwmons) = std::fs::read_dir(device.join("hwmon")) {
            for h in hwmons.flatten() {
                let p = h.path();
                for idx in 1..=3 {
                    if temp.is_none() {
                        temp = crate::power::read_millideg(&p.join(format!("temp{idx}_input")));
                    }
                }
                if power.is_none() {
                    power = crate::power::read_microwatts(&p.join("power1_average"))
                        .or_else(|| crate::power::read_microwatts(&p.join("power1_input")));
                }
            }
        }
        if pct.is_none() && temp.is_none() && power.is_none() {
            continue;
        }
        let vendor = std::fs::read_to_string(device.join("vendor")).unwrap_or_default();
        names.push(format!("GPU {} {}", file_name, vendor.trim()));
        pcts.push(pct);
        temps.push(temp);
        powers.push(power);
    }
    if names.is_empty() {
        return None;
    }
    Some(GpuSample {
        name: names.join(" + "),
        pct: mean_opt(&pcts),
        temp_c: max_opt(&temps),
        power_w: sum_opt(&powers),
    })
}
