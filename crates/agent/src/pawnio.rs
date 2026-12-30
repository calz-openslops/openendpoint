//! Pure-Rust Windows CPU Thermal & RAPL Power reader via the Microsoft-signed PawnIO driver.
//!
//! Uses official signed PawnIO modules (LGPL-2.1-or-later, `namazso/PawnIO.Modules` v0.2.12):
//! - `AMDFamily17.bin` — AMD Ryzen Zen 1/2/3/4/5 (Family 17h–1Ah, including Ryzen 9000)
//! - `IntelMSR.bin`    — Intel Core / Xeon / Pentium / Celeron / Core Ultra
//! - `AMDFamily10.bin` — Legacy AMD FX / A-Series / Phenom (Family 10h–16h)
//!
//! Zero WinRing0, zero unsigned drivers, zero PowerShell overhead (< 0.1 ms per sample).

#![cfg(windows)]

use sha2::{Digest, Sha256};
use std::ffi::c_void;
use std::path::Path;
use std::time::{Duration, Instant};
use tracing::{info, warn};

const PAWNIO_SETUP_URL: &str =
    "https://github.com/namazso/PawnIO.Setup/releases/download/2.2.0/PawnIO_setup.exe";
const PAWNIO_SETUP_SHA256: &str =
    "1f519a22e47187f70a1379a48ca604981c4fcf694f4e65b734aaa74a9fba3032";

const MOD_AMD_FAM17: &[u8] = include_bytes!("../pawnio_modules/AMDFamily17.bin");
const MOD_INTEL_MSR: &[u8] = include_bytes!("../pawnio_modules/IntelMSR.bin");
const MOD_AMD_FAM10: &[u8] = include_bytes!("../pawnio_modules/AMDFamily10.bin");

// Verified from namazso/PawnIO/include/pawnio_um.h
// CTL_CODE(41394, fn, METHOD_BUFFERED=0, FILE_ANY_ACCESS=0)
const IOCTL_PIO_LOAD_BINARY: u32 = (41394 << 16) | (0x821 << 2);
const IOCTL_PIO_EXECUTE_FN: u32 = (41394 << 16) | (0x841 << 2);

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const SYNCHRONIZE: u32 = 0x0010_0000;
const FILE_SHARE_ALL: u32 = 0x0000_0007;
const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x0000_0020;
const OBJ_CASE_INSENSITIVE: u32 = 0x0000_0040;

#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *const u16,
}

#[repr(C)]
struct ObjectAttributes {
    length: u32,
    root_directory: *mut c_void,
    object_name: *const UnicodeString,
    attributes: u32,
    security_descriptor: *mut c_void,
    security_quality_of_service: *mut c_void,
}

#[repr(C)]
struct IoStatusBlock {
    status_or_ptr: usize,
    information: usize,
}

type NtOpenFileFn = unsafe extern "system" fn(
    file_handle: *mut *mut c_void,
    desired_access: u32,
    object_attributes: *const ObjectAttributes,
    io_status_block: *mut IoStatusBlock,
    share_access: u32,
    open_options: u32,
) -> i32;

extern "system" {
    fn GetModuleHandleA(lp_module_name: *const u8) -> *mut c_void;
    fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *mut c_void;
    fn DeviceIoControl(
        h_device: *mut c_void,
        dw_io_control_code: u32,
        lp_in_buffer: *const c_void,
        n_in_buffer_size: u32,
        lp_out_buffer: *mut c_void,
        n_out_buffer_size: u32,
        lp_bytes_returned: *mut u32,
        lp_overlapped: *mut c_void,
    ) -> i32;
    fn CloseHandle(h_object: *mut c_void) -> i32;
}

struct PawnHandle {
    raw: *mut c_void,
}

// Handle is only used from the single-threaded collector loop.
unsafe impl Send for PawnHandle {}

impl Drop for PawnHandle {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe {
                CloseHandle(self.raw);
            }
            self.raw = std::ptr::null_mut();
        }
    }
}

impl PawnHandle {
    fn open() -> Option<Self> {
        unsafe {
            let ntdll = GetModuleHandleA(b"ntdll.dll\0".as_ptr());
            if ntdll.is_null() {
                return None;
            }
            let proc = GetProcAddress(ntdll, b"NtOpenFile\0".as_ptr());
            if proc.is_null() {
                return None;
            }
            let nt_open_file: NtOpenFileFn = std::mem::transmute(proc);

            // UTF-16 "\Device\PawnIO"
            let path: Vec<u16> = "\\Device\\PawnIO".encode_utf16().chain(Some(0)).collect();
            let byte_len = ((path.len() - 1) * 2) as u16;
            let ustr = UnicodeString {
                length: byte_len,
                maximum_length: (path.len() * 2) as u16,
                buffer: path.as_ptr(),
            };
            let attr = ObjectAttributes {
                length: std::mem::size_of::<ObjectAttributes>() as u32,
                root_directory: std::ptr::null_mut(),
                object_name: &ustr,
                attributes: OBJ_CASE_INSENSITIVE,
                security_descriptor: std::ptr::null_mut(),
                security_quality_of_service: std::ptr::null_mut(),
            };
            let mut iosb = IoStatusBlock {
                status_or_ptr: 0,
                information: 0,
            };
            let mut handle: *mut c_void = std::ptr::null_mut();
            let status = nt_open_file(
                &mut handle,
                GENERIC_READ | GENERIC_WRITE | SYNCHRONIZE,
                &attr,
                &mut iosb,
                FILE_SHARE_ALL,
                FILE_SYNCHRONOUS_IO_NONALERT,
            );
            if status >= 0 && !handle.is_null() {
                Some(Self { raw: handle })
            } else {
                None
            }
        }
    }

    fn load_binary(&self, blob: &[u8]) -> bool {
        let mut returned: u32 = 0;
        let ok = unsafe {
            DeviceIoControl(
                self.raw,
                IOCTL_PIO_LOAD_BINARY,
                blob.as_ptr() as *const c_void,
                blob.len() as u32,
                std::ptr::null_mut(),
                0,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        ok != 0
    }

    fn execute(&self, fn_name: &str, inputs: &[u64], out_len: usize) -> Option<Vec<u64>> {
        let name_bytes = fn_name.as_bytes();
        if name_bytes.len() >= 32 {
            return None;
        }
        let mut in_buf = vec![0u8; 32 + inputs.len() * 8];
        in_buf[..name_bytes.len()].copy_from_slice(name_bytes);
        for (i, v) in inputs.iter().enumerate() {
            in_buf[32 + i * 8..32 + (i + 1) * 8].copy_from_slice(&v.to_le_bytes());
        }
        let mut out_buf = vec![0u64; out_len.max(1)];
        let mut returned: u32 = 0;
        let ok = unsafe {
            DeviceIoControl(
                self.raw,
                IOCTL_PIO_EXECUTE_FN,
                in_buf.as_ptr() as *const c_void,
                in_buf.len() as u32,
                out_buf.as_mut_ptr() as *mut c_void,
                (out_len * 8) as u32,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return None;
        }
        let count = (returned as usize) / 8;
        out_buf.truncate(count);
        Some(out_buf)
    }
}

#[derive(Debug, Clone, Copy)]
enum CpuBackend {
    AmdFam17 { energy_unit: Option<f64> },
    IntelMsr { tj_max: f64, energy_unit: Option<f64> },
    AmdFam10,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct PawnIoReading {
    pub cpu_temp_c: Option<f64>,
    pub cpu_power_w: Option<f64>,
}

pub struct PawnIoCpuSensor {
    handle: Option<PawnHandle>,
    backend: Option<CpuBackend>,
    prev_energy: Option<(u32, Instant)>,
    last_init_retry: Option<Instant>,
}

impl PawnIoCpuSensor {
    pub fn new() -> Self {
        let mut s = Self {
            handle: None,
            backend: None,
            prev_energy: None,
            last_init_retry: None,
        };
        s.try_init();
        s
    }

    pub fn is_ready(&self) -> bool {
        self.handle.is_some() && self.backend.is_some()
    }

    fn try_init(&mut self) {
        self.last_init_retry = Some(Instant::now());

        // 1) AMD Ryzen (Family 17h / 19h / 1Ah — Zen 1 through Zen 5 / Ryzen 9000)
        if let Some(h) = PawnHandle::open() {
            if h.load_binary(MOD_AMD_FAM17) {
                let energy_unit = h
                    .execute("ioctl_read_msr", &[0xC001_0299], 1)
                    .and_then(|v| v.first().copied())
                    .map(|u| 0.5_f64.powi(((u >> 8) & 0x1F) as i32))
                    .filter(|e| e.is_finite() && *e > 0.0 && *e < 1.0);
                info!("PawnIO CPU sensor initialized (AMD Family 17h-1Ah / Ryzen)");
                self.handle = Some(h);
                self.backend = Some(CpuBackend::AmdFam17 { energy_unit });
                return;
            }
        } else {
            return;
        }

        // 2) Intel Core / Xeon / Pentium / Celeron / Core Ultra
        if let Some(h) = PawnHandle::open() {
            if h.load_binary(MOD_INTEL_MSR) {
                let tj_max = h
                    .execute("ioctl_read_msr", &[0x0000_01A2], 1)
                    .and_then(|v| v.first().copied())
                    .map(|u| ((u >> 16) & 0xFF) as f64)
                    .filter(|t| *t >= 60.0 && *t <= 125.0)
                    .unwrap_or(100.0);
                let energy_unit = h
                    .execute("ioctl_read_msr", &[0x0000_0606], 1)
                    .and_then(|v| v.first().copied())
                    .map(|u| 0.5_f64.powi(((u >> 8) & 0x1F) as i32))
                    .filter(|e| e.is_finite() && *e > 0.0 && *e < 1.0);
                info!(tj_max, "PawnIO CPU sensor initialized (Intel MSR)");
                self.handle = Some(h);
                self.backend = Some(CpuBackend::IntelMsr {
                    tj_max,
                    energy_unit,
                });
                return;
            }
        }

        // 3) Legacy AMD FX / A-Series / Phenom (Family 10h-16h)
        if let Some(h) = PawnHandle::open() {
            if h.load_binary(MOD_AMD_FAM10) {
                info!("PawnIO CPU sensor initialized (AMD Family 10h-16h)");
                self.handle = Some(h);
                self.backend = Some(CpuBackend::AmdFam10);
            }
        }
    }

    pub fn sample(&mut self) -> PawnIoReading {
        if !self.is_ready() {
            let should_retry = self
                .last_init_retry
                .map(|t| t.elapsed() >= Duration::from_secs(120))
                .unwrap_or(true);
            if should_retry {
                self.try_init();
            }
        }
        let (Some(h), Some(backend)) = (self.handle.as_ref(), self.backend) else {
            return PawnIoReading::default();
        };

        let (cpu_temp_c, raw_energy, energy_unit) = match backend {
            CpuBackend::AmdFam17 { energy_unit } => {
                // F17H_M01H_REPORTED_TEMP_CTRL_OFFSET = 0x00059800 (exact Linux k10temp register)
                let cpu_temp_c = h
                    .execute("ioctl_read_smn", &[0x0005_9800], 1)
                    .and_then(|v| v.first().copied())
                    .and_then(|raw| {
                        let mut temp = ((raw >> 21) & 0x7FF) as f64 * 0.125;
                        if (raw & (1 << 19)) != 0 {
                            temp -= 49.0;
                        }
                        if temp > 5.0 && temp < 125.0 {
                            Some(temp)
                        } else {
                            None
                        }
                    });

                let raw_energy = energy_unit.and_then(|_| {
                    h.execute("ioctl_read_msr", &[0xC001_029B], 1)?
                        .first()
                        .copied()
                        .map(|v| v as u32)
                });
                (cpu_temp_c, raw_energy, energy_unit)
            }
            CpuBackend::IntelMsr {
                tj_max,
                energy_unit,
            } => {
                // Prefer Package Thermal Status (0x1B1), fall back to Core Thermal Status (0x19C)
                let cpu_temp_c = h
                    .execute("ioctl_read_msr", &[0x0000_01B1], 1)
                    .or_else(|| h.execute("ioctl_read_msr", &[0x0000_019C], 1))
                    .and_then(|v| v.first().copied())
                    .and_then(|raw| {
                        if (raw >> 31) & 1 == 0 {
                            return None;
                        }
                        let digital_readout = ((raw >> 16) & 0x7F) as f64;
                        let temp = tj_max - digital_readout;
                        if temp > 5.0 && temp < 125.0 {
                            Some(temp)
                        } else {
                            None
                        }
                    });

                let raw_energy = energy_unit.and_then(|_| {
                    h.execute("ioctl_read_msr", &[0x0000_0611], 1)?
                        .first()
                        .copied()
                        .map(|v| v as u32)
                });
                (cpu_temp_c, raw_energy, energy_unit)
            }
            CpuBackend::AmdFam10 => {
                let raw = h
                    .execute("ioctl_read_smu", &[0xD820_0CA4], 1)
                    .or_else(|| h.execute("ioctl_read_miscctl", &[0, 0xA4], 1))
                    .and_then(|v| v.first().copied());
                let cpu_temp_c = raw.and_then(|v| {
                    let temp = ((v >> 21) & 0x7FF) as f64 * 0.125;
                    if temp > 5.0 && temp < 125.0 {
                        Some(temp)
                    } else {
                        None
                    }
                });
                (cpu_temp_c, None, None)
            }
        };

        let cpu_power_w = match (raw_energy, energy_unit) {
            (Some(raw), Some(unit)) => self.delta_power_w(raw, unit),
            _ => None,
        };

        PawnIoReading {
            cpu_temp_c,
            cpu_power_w,
        }
    }

    fn delta_power_w(&mut self, current_raw: u32, energy_unit: f64) -> Option<f64> {
        let now = Instant::now();
        let prev = self.prev_energy.replace((current_raw, now))?;
        let secs = prev.1.elapsed().as_secs_f64();
        if secs < 0.2 || secs > 3600.0 {
            return None;
        }
        let delta = current_raw.wrapping_sub(prev.0) as f64;
        let watts = (delta * energy_unit) / secs;
        if watts.is_finite() && watts >= 0.5 && watts <= 600.0 {
            Some(watts)
        } else {
            None
        }
    }
}

/// Silently install the Microsoft-signed PawnIO 2.2.0 driver once if not yet present on Windows.
/// Verifies exact SHA-256 before executing `PawnIO_setup.exe -install -silent`.
pub async fn ensure_pawnio_installed(state_dir: &Path, client: &crate::client::ApiClient) {
    if PawnHandle::open().is_some() {
        return;
    }
    let marker = state_dir.join("pawnio_setup_attempt.ts");
    if let Ok(meta) = std::fs::metadata(&marker) {
        if let Ok(modified) = meta.modified() {
            if modified.elapsed().unwrap_or(Duration::from_secs(0)) < Duration::from_secs(12 * 3600)
            {
                return;
            }
        }
    }
    let _ = std::fs::create_dir_all(state_dir);
    let _ = std::fs::write(&marker, format!("{}", openendpoint_common::now_ms()));

    info!("PawnIO driver not detected; downloading official Microsoft-signed PawnIO 2.2.0 for CPU thermal sensors");

    // Try OpenEndpoint server cache first (for offline/LAN school networks), then official GitHub release
    let bytes = match client.download("/download/PawnIO_setup.exe").await {
        Ok(b) if !b.is_empty() => Ok(b),
        _ => {
            match reqwest::Client::builder()
                .user_agent(concat!("OpenEndpointAgent/", env!("CARGO_PKG_VERSION")))
                .timeout(Duration::from_secs(60))
                .build()
            {
                Ok(http) => match http.get(PAWNIO_SETUP_URL).send().await {
                    Ok(res) if res.status().is_success() => res
                        .bytes()
                        .await
                        .map(|b| b.to_vec())
                        .map_err(|e| anyhow::anyhow!("{e}")),
                    Ok(res) => Err(anyhow::anyhow!("HTTP {}", res.status())),
                    Err(e) => Err(anyhow::anyhow!("{e}")),
                },
                Err(e) => Err(anyhow::anyhow!("{e}")),
            }
        }
    };

    let Ok(bytes) = bytes else {
        warn!("could not download PawnIO_setup.exe; falling back to WMI thermal sensors");
        return;
    };

    let sha = hex::encode(Sha256::digest(&bytes));
    if !sha.eq_ignore_ascii_case(PAWNIO_SETUP_SHA256) {
        warn!(got = %sha, "PawnIO_setup.exe SHA-256 mismatch; aborting driver install");
        return;
    }

    let setup_path = state_dir.join("PawnIO_setup.exe");
    if let Err(e) = std::fs::write(&setup_path, &bytes) {
        warn!(error = %e, "failed writing PawnIO_setup.exe");
        return;
    }

    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let status = std::process::Command::new(&setup_path)
        .args(["-install", "-silent"])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    let _ = std::fs::remove_file(&setup_path);

    match status {
        Ok(s) if s.success() => {
            info!("PawnIO driver installed silently; hardware CPU thermal & RAPL sensors ready");
        }
        Ok(s) => {
            warn!(code = ?s.code(), "PawnIO silent install exited non-zero; falling back to WMI");
        }
        Err(e) => {
            warn!(error = %e, "failed launching PawnIO_setup.exe");
        }
    }
}
