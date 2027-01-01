//! Native pure-Rust SMART & NVMe Health Log reader for both Windows and Linux.
//! Zero external tools (`smartctl`) or third-party kernel drivers required:
//! - Windows: Win32 `IOCTL_STORAGE_QUERY_PROPERTY` (NVMe Log Page 0x02 + StorageDeviceTemperatureProperty)
//!   and `SMART_RCV_DRIVE_DATA` (ATA SMART Read Data for SATA SSD/HDD) via `\\.\PhysicalDrive{N}`.
//! - Linux: `NVME_IOCTL_ADMIN_CMD` (NVMe Log Page 0x02) on `/dev/nvme*` and `SG_IO` ATA PASS-THROUGH(16)
//!   (ATA SMART Read Data) on `/dev/sd*`, plus sysfs `hwmon` (`nvme` / `drivetemp`).

#[derive(Debug, Clone, Default)]
pub struct DriveSmart {
    pub temp_c: Option<f64>,
    pub lifespan_pct: Option<f64>,
    pub health_status: Option<String>,
    pub power_on_hours: Option<u64>,
    pub io_errors: Option<u64>,
}

#[allow(dead_code)]
impl DriveSmart {
    pub fn is_empty(&self) -> bool {
        self.temp_c.is_none()
            && self.lifespan_pct.is_none()
            && self.power_on_hours.is_none()
            && self.io_errors.is_none()
    }

    pub fn merge_fallback(&mut self, other: DriveSmart) {
        if self.temp_c.is_none() {
            self.temp_c = other.temp_c;
        }
        if self.lifespan_pct.is_none() {
            self.lifespan_pct = other.lifespan_pct;
        }
        if self.health_status.is_none() {
            self.health_status = other.health_status;
        }
        if self.power_on_hours.is_none() {
            self.power_on_hours = other.power_on_hours;
        }
        if self.io_errors.is_none() {
            self.io_errors = other.io_errors;
        }
    }
}

/// Parse a 512-byte NVM Express SMART / Health Information Log (Log Page 0x02).
pub fn parse_nvme_smart_log(buf: &[u8]) -> DriveSmart {
    if buf.len() < 192 {
        return DriveSmart::default();
    }
    let critical_warning = buf[0];
    let temp_k = u16::from_le_bytes([buf[1], buf[2]]);
    let temp_c = if temp_k > 273 && temp_k < 400 {
        Some((temp_k - 273) as f64)
    } else {
        None
    };

    // Byte 5: Percentage Used (0..=100, can exceed 100 on heavily worn drives)
    let pct_used = buf[5] as f64;
    let lifespan_pct = Some((100.0 - pct_used).clamp(0.0, 100.0));

    let poh_raw = u128::from_le_bytes(buf[128..144].try_into().unwrap_or([0u8; 16]));
    let power_on_hours = if poh_raw > 0 && poh_raw < 10_000_000 {
        Some(poh_raw as u64)
    } else {
        None
    };

    let media_errs = u128::from_le_bytes(buf[160..176].try_into().unwrap_or([0u8; 16])) as u64;
    let health_status = if critical_warning != 0 {
        Some("Unhealthy".into())
    } else if pct_used >= 90.0 {
        Some("Warning".into())
    } else {
        Some("Healthy".into())
    };

    DriveSmart {
        temp_c,
        lifespan_pct,
        health_status,
        power_on_hours,
        io_errors: Some(media_errs),
    }
}

/// Parse a 512-byte ATA SMART Read Data (0xB0 / 0xD0) attribute table (SATA SSD & HDD).
pub fn parse_ata_smart_data(buf: &[u8]) -> DriveSmart {
    if buf.len() < 362 {
        return DriveSmart::default();
    }

    let mut temp_194: Option<f64> = None;
    let mut temp_190: Option<f64> = None;
    let mut ssd_life_primary: Option<(u8, f64)> = None; // (priority, pct)
    let mut reserved_space_232: Option<f64> = None;
    let mut power_on_hours: Option<u64> = None;
    // Separate true active unreadable sectors (197 Current Pending + 198 Offline Uncorrectable)
    // from already-remapped spare sectors (5 Reallocated_Sector_Ct).
    // Note: Attribute 187 (Reported_Uncorrect) is intentionally excluded from active I/O errors
    // because Seagate/Dell OEM HDDs accumulate historical ECC counts there even when healthy.
    let mut active_bad_sectors: u64 = 0;
    let mut reallocated_sectors: u64 = 0;
    let mut reallocated_norm: Option<u8> = None;
    let mut saw_any_attr = false;
    let mut saw_health_attr = false;

    for i in 0..30 {
        let off = 2 + i * 12;
        if off + 12 > buf.len() {
            break;
        }
        let id = buf[off];
        if id == 0 {
            continue;
        }
        saw_any_attr = true;
        let current_val = buf[off + 3];
        let raw = &buf[off + 5..off + 11];
        let raw_u32 = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
        let raw_u16 = u16::from_le_bytes([raw[0], raw[1]]);

        match id {
            // 194: Temperature_Celsius, 190: Airflow_Temperature_Cel
            194 => {
                let c = raw[0] as f64;
                if (10.0..=115.0).contains(&c) {
                    temp_194 = Some(c);
                }
            }
            190 => {
                let c = raw[0] as f64;
                if (10.0..=115.0).contains(&c) {
                    temp_190 = Some(c);
                }
            }
            // Standard SSD remaining-life / wearout attributes (normalized 0..=100)
            // Lower priority number = preferred attribute.
            231 | 233 | 202 | 177 | 169 | 230 => {
                if current_val <= 100 {
                    let prio = match id {
                        231 => 1, // SSD_Life_Left (Kingston, Sandisk, Micron)
                        233 => 2, // Media_Wearout_Indicator (Intel, Crucial, ADATA, WD)
                        202 => 3, // Percent_Lifetime_Remain (Crucial MX/BX)
                        177 => 4, // Wear_Leveling_Count (Samsung 850/860/870)
                        169 => 5, // Remaining_Lifetime_Perc (Phison/Realtek/Silicon Power)
                        _ => 6,   // 230
                    };
                    if ssd_life_primary.map(|(p, _)| prio < p).unwrap_or(true) {
                        ssd_life_primary = Some((prio, current_val as f64));
                    }
                }
            }
            232 => {
                if current_val <= 100 {
                    reserved_space_232 = Some(current_val as f64);
                }
            }
            // 9: Power_On_Hours
            9 => {
                let h = if raw_u32 > 0 && raw_u32 < 500_000 {
                    raw_u32 as u64
                } else if raw_u16 > 0 {
                    raw_u16 as u64
                } else {
                    0
                };
                if h > 0 {
                    power_on_hours = Some(h);
                }
            }
            // 5: Reallocated_Sector_Ct (sectors already remapped onto healthy spare area)
            5 => {
                saw_health_attr = true;
                if raw_u16 != 0xFFFF {
                    reallocated_sectors = raw_u16 as u64;
                }
                if (1..=100).contains(&current_val) {
                    reallocated_norm = Some(current_val);
                }
            }
            // 197: Current_Pending_Sector, 198: Offline_Uncorrectable (real active bad sectors)
            197 | 198 => {
                saw_health_attr = true;
                if raw_u16 != 0xFFFF {
                    active_bad_sectors = active_bad_sectors.saturating_add(raw_u16 as u64);
                }
            }
            _ => {}
        }
    }

    if !saw_any_attr {
        return DriveSmart::default();
    }

    let temp_c = temp_194.or(temp_190);
    let lifespan_pct = ssd_life_primary
        .map(|(_, v)| v)
        .or(reserved_space_232)
        .or_else(|| {
            // For SATA HDDs without SSD flash-wear attributes, derive health % gently from
            // active unreadable sectors + manufacturer-normalized spare sector health (ID 5).
            if saw_health_attr {
                let spare_score = if reallocated_sectors == 0 {
                    100.0
                } else if let Some(norm) = reallocated_norm {
                    norm as f64
                } else {
                    (100.0 - (reallocated_sectors as f64 * 0.5)).max(25.0)
                };
                let penalty = if active_bad_sectors == 0 {
                    0.0
                } else if active_bad_sectors <= 5 {
                    active_bad_sectors as f64 * 4.0
                } else {
                    20.0 + ((active_bad_sectors - 5).min(75) as f64)
                };
                Some((spare_score - penalty).clamp(5.0, 100.0))
            } else {
                None
            }
        });

    let health_status = if active_bad_sectors >= 20
        || reallocated_sectors >= 100
        || lifespan_pct.map(|l| l <= 10.0).unwrap_or(false)
    {
        Some("Unhealthy".into())
    } else if active_bad_sectors > 0
        || reallocated_sectors >= 32
        || lifespan_pct.map(|l| l <= 30.0).unwrap_or(false)
    {
        Some("Warning".into())
    } else {
        Some("Healthy".into())
    };

    DriveSmart {
        temp_c,
        lifespan_pct,
        health_status,
        power_on_hours,
        io_errors: if saw_health_attr {
            Some(active_bad_sectors)
        } else {
            None
        },
    }
}

// ---------------------------------------------------------------------------
// Windows Native Win32 Storage IOCTLs (\\.\PhysicalDrive{N})
// ---------------------------------------------------------------------------

#[cfg(windows)]
pub fn read_windows_drive_smart(disk_id: &str, is_nvme: bool) -> DriveSmart {
    let Ok(num) = disk_id.trim().parse::<u32>() else {
        return DriveSmart::default();
    };
    let mut result = DriveSmart::default();
    let Some(handle) = win::open_physical_drive(num) else {
        return result;
    };

    if is_nvme {
        if let Some(buf) = win::query_nvme_health_log(handle.0) {
            result = parse_nvme_smart_log(&buf);
        }
        // Fallback: StorageDeviceTemperatureProperty (works even when protocol passthrough is blocked by RAID/VMD)
        if result.temp_c.is_none() {
            result.temp_c = win::query_storage_temperature(handle.0);
        }
    } else {
        if let Some(buf) = win::query_ata_smart_data(handle.0, num as u8) {
            result = parse_ata_smart_data(&buf);
        }
        if result.temp_c.is_none() {
            result.temp_c = win::query_storage_temperature(handle.0);
        }
        // Some USB/SATA/NVMe bridges expose NVMe log page even when reported generically
        if result.is_empty() {
            if let Some(buf) = win::query_nvme_health_log(handle.0) {
                result.merge_fallback(parse_nvme_smart_log(&buf));
            }
        }
    }

    result
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;

    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const FILE_SHARE_READ: u32 = 0x0000_0001;
    const FILE_SHARE_WRITE: u32 = 0x0000_0002;
    const OPEN_EXISTING: u32 = 3;
    const INVALID_HANDLE_VALUE: isize = -1;

    const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
    const SMART_RCV_DRIVE_DATA: u32 = 0x0007_C088;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(
            lpFileName: *const u16,
            dwDesiredAccess: u32,
            dwShareMode: u32,
            lpSecurityAttributes: *const c_void,
            dwCreationDisposition: u32,
            dwFlagsAndAttributes: u32,
            hTemplateFile: isize,
        ) -> isize;
        fn DeviceIoControl(
            hDevice: isize,
            dwIoControlCode: u32,
            lpInBuffer: *const c_void,
            nInBufferSize: u32,
            lpOutBuffer: *mut c_void,
            nOutBufferSize: u32,
            lpBytesReturned: *mut u32,
            lpOverlapped: *mut c_void,
        ) -> i32;
        fn CloseHandle(hObject: isize) -> i32;
    }

    pub struct DriveHandle(pub isize);
    impl Drop for DriveHandle {
        fn drop(&mut self) {
            if self.0 != 0 && self.0 != INVALID_HANDLE_VALUE {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    pub fn open_physical_drive(num: u32) -> Option<DriveHandle> {
        let path = format!("\\\\.\\PhysicalDrive{num}\0");
        let wide: Vec<u16> = path.encode_utf16().collect();
        let h = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                0,
            )
        };
        if h != 0 && h != INVALID_HANDLE_VALUE {
            return Some(DriveHandle(h));
        }
        // Fallback read-only open (works for IOCTL_STORAGE_QUERY_PROPERTY on some systems)
        let h2 = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                0,
            )
        };
        if h2 != 0 && h2 != INVALID_HANDLE_VALUE {
            Some(DriveHandle(h2))
        } else {
            None
        }
    }

    /// Query NVMe SMART / Health Information Log (Log Page 0x02, 512 bytes) via Win32 `IOCTL_STORAGE_QUERY_PROPERTY`.
    pub fn query_nvme_health_log(handle: isize) -> Option<[u8; 512]> {
        // Layout: STORAGE_PROPERTY_QUERY (PropertyId=49, QueryType=0 -> 8 bytes)
        // followed by STORAGE_PROTOCOL_SPECIFIC_DATA (40 bytes) + 512-byte output buffer.
        const HEADER_QUERY_LEN: usize = 8;
        const PROTO_SPEC_LEN: usize = 40;
        const TOTAL_LEN: usize = HEADER_QUERY_LEN + PROTO_SPEC_LEN + 512;

        // Try both StorageAdapterProtocolSpecificProperty (49) and StorageDeviceProtocolSpecificProperty (51)
        for prop_id in [49u32, 51u32] {
            let mut buf = vec![0u8; TOTAL_LEN];
            // STORAGE_PROPERTY_QUERY
            buf[0..4].copy_from_slice(&prop_id.to_le_bytes());
            buf[4..8].copy_from_slice(&0u32.to_le_bytes()); // PropertyStandardQuery
            // STORAGE_PROTOCOL_SPECIFIC_DATA at offset 8
            let p = HEADER_QUERY_LEN;
            buf[p..p + 4].copy_from_slice(&3u32.to_le_bytes()); // ProtocolTypeNvme = 3
            buf[p + 4..p + 8].copy_from_slice(&2u32.to_le_bytes()); // NVMeDataTypeLogPage = 2
            buf[p + 8..p + 12].copy_from_slice(&2u32.to_le_bytes()); // NVME_LOG_PAGE_HEALTH_INFO = 2
            buf[p + 12..p + 16].copy_from_slice(&0u32.to_le_bytes()); // SubValue = 0 (global namespace)
            buf[p + 16..p + 20].copy_from_slice(&(PROTO_SPEC_LEN as u32).to_le_bytes()); // ProtocolDataOffset = 40
            buf[p + 20..p + 24].copy_from_slice(&512u32.to_le_bytes()); // ProtocolDataLength = 512

            let mut returned: u32 = 0;
            let ok = unsafe {
                DeviceIoControl(
                    handle,
                    IOCTL_STORAGE_QUERY_PROPERTY,
                    buf.as_ptr() as *const c_void,
                    buf.len() as u32,
                    buf.as_mut_ptr() as *mut c_void,
                    buf.len() as u32,
                    &mut returned,
                    std::ptr::null_mut(),
                )
            };
            if ok != 0 && (returned as usize) >= HEADER_QUERY_LEN + PROTO_SPEC_LEN + 192 {
                // Response is STORAGE_PROTOCOL_DATA_DESCRIPTOR (8-byte header + 40-byte ProtocolSpecificData + data)
                let data_offset = u32::from_le_bytes(buf[p + 16..p + 20].try_into().ok()?) as usize;
                let data_len = u32::from_le_bytes(buf[p + 20..p + 24].try_into().ok()?) as usize;
                let start = p + data_offset;
                if data_len >= 192 && start + 512 <= buf.len() {
                    let mut out = [0u8; 512];
                    out.copy_from_slice(&buf[start..start + 512]);
                    // Sanity check: non-zero temperature Kelvin bytes
                    let tk = u16::from_le_bytes([out[1], out[2]]);
                    if tk > 273 && tk < 400 {
                        return Some(out);
                    }
                }
            }
        }
        None
    }

    /// Query universal Windows `StorageDeviceTemperatureProperty` (PropertyId = 50) in Celsius.
    pub fn query_storage_temperature(handle: isize) -> Option<f64> {
        let mut query = [0u8; 12];
        query[0..4].copy_from_slice(&50u32.to_le_bytes()); // StorageDeviceTemperatureProperty
        query[4..8].copy_from_slice(&0u32.to_le_bytes()); // PropertyStandardQuery

        let mut out = [0u8; 512];
        let mut returned: u32 = 0;
        let ok = unsafe {
            DeviceIoControl(
                handle,
                IOCTL_STORAGE_QUERY_PROPERTY,
                query.as_ptr() as *const c_void,
                query.len() as u32,
                out.as_mut_ptr() as *mut c_void,
                out.len() as u32,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 || returned < 40 {
            return None;
        }
        // STORAGE_TEMPERATURE_DATA_DESCRIPTOR:
        // 0..4 Version, 4..8 Size, 8..10 CriticalTemp, 10..12 WarningTemp, 12..14 InfoCount, 14..16 Reserved0,
        // 16..24 Reserved1, 24..40 TemperatureInfo[0] (Index: u16, Temperature: i16 at offset 26..28)
        let info_count = u16::from_le_bytes([out[12], out[13]]) as usize;
        if info_count == 0 {
            return None;
        }
        let temp = i16::from_le_bytes([out[26], out[27]]) as f64;
        if (5.0..=115.0).contains(&temp) {
            Some(temp)
        } else {
            None
        }
    }

    /// Query 512-byte ATA SMART Read Data via Win32 `SMART_RCV_DRIVE_DATA` (for SATA SSD & HDD).
    pub fn query_ata_smart_data(handle: isize, drive_num: u8) -> Option<[u8; 512]> {
        // SENDCMDINPARAMS (packed, 33 bytes):
        // 0..4 cBufferSize (512), 4..12 IDEREGS (Features=0xD0, SectorCount=1, SectorNumber=1,
        // CylLow=0x4F, CylHigh=0xC2, DriveHead=0xA0, Command=0xB0, Reserved=0), 12 bDriveNumber
        let mut in_buf = [0u8; 33];
        in_buf[0..4].copy_from_slice(&512u32.to_le_bytes());
        in_buf[4] = 0xD0; // READ_ATTRIBUTES
        in_buf[5] = 1; // bSectorCountReg
        in_buf[6] = 1; // bSectorNumberReg
        in_buf[7] = 0x4F; // SMART_CYL_LOW
        in_buf[8] = 0xC2; // SMART_CYL_HI
        in_buf[9] = 0xA0; // bDriveHeadReg
        in_buf[10] = 0xB0; // SMART_CMD
        in_buf[12] = drive_num;

        // SENDCMDOUTPARAMS (packed: 4-byte cBufferSize + 12-byte DRIVERSTATUS + 512-byte bBuffer = 528 bytes)
        let mut out_buf = [0u8; 528];
        let mut returned: u32 = 0;
        let ok = unsafe {
            DeviceIoControl(
                handle,
                SMART_RCV_DRIVE_DATA,
                in_buf.as_ptr() as *const c_void,
                in_buf.len() as u32,
                out_buf.as_mut_ptr() as *mut c_void,
                out_buf.len() as u32,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 || (returned as usize) < 528 {
            return None;
        }
        // DRIVERSTATUS.bDriverError at byte 4 (0 = no error)
        if out_buf[4] != 0 {
            return None;
        }
        let mut smart = [0u8; 512];
        smart.copy_from_slice(&out_buf[16..528]);
        Some(smart)
    }
}

// ---------------------------------------------------------------------------
// Linux Native Kernel IOCTLs (NVME_IOCTL_ADMIN_CMD + SG_IO ATA PASS-THROUGH)
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
pub fn read_linux_drive_smart_native(dev_name: &str) -> DriveSmart {
    if dev_name.starts_with("nvme") {
        // Map nvme0n1 -> controller char device /dev/nvme0 (or fall back to /dev/nvme0n1)
        let ctrl = dev_name
            .find('n')
            .and_then(|pos| dev_name[pos + 1..].find('n').map(|p2| &dev_name[..pos + 1 + p2]))
            .unwrap_or(dev_name);
        for path in [format!("/dev/{ctrl}"), format!("/dev/{dev_name}")] {
            if let Some(buf) = linux_ioctl::read_nvme_health_log(&path) {
                return parse_nvme_smart_log(&buf);
            }
        }
        DriveSmart::default()
    } else {
        let path = format!("/dev/{dev_name}");
        if let Some(buf) = linux_ioctl::read_ata_smart_via_sg_io(&path) {
            return parse_ata_smart_data(&buf);
        }
        DriveSmart::default()
    }
}

#[cfg(target_os = "linux")]
mod linux_ioctl {
    use std::fs::OpenOptions;
    use std::os::unix::io::AsRawFd;

    // _IOWR('N', 0x41, struct nvme_admin_cmd) -> 0xC048_4E41
    const NVME_IOCTL_ADMIN_CMD: usize = 0xC048_4E41;
    // SG_IO ioctl number -> 0x2285
    const SG_IO: usize = 0x2285;
    const SG_DXFER_FROM_DEV: i32 = -3;

    extern "C" {
        fn ioctl(fd: i32, request: usize, ...) -> i32;
    }

    #[repr(C)]
    struct NvmeAdminCmd {
        opcode: u8,
        flags: u8,
        rsvd1: u16,
        nsid: u32,
        cdw2: u32,
        cdw3: u32,
        metadata: u64,
        addr: u64,
        metadata_len: u32,
        data_len: u32,
        cdw10: u32,
        cdw11: u32,
        cdw12: u32,
        cdw13: u32,
        cdw14: u32,
        cdw15: u32,
        timeout_ms: u32,
        result: u32,
    }

    pub fn read_nvme_health_log(dev_path: &str) -> Option<[u8; 512]> {
        let file = OpenOptions::new().read(true).open(dev_path).ok()?;
        let mut data = [0u8; 512];
        // Get Log Page (opcode 0x02), Log Page 0x02 (SMART/Health), NUMDL = 127 (512 bytes / 4 - 1)
        let mut cmd = NvmeAdminCmd {
            opcode: 0x02,
            flags: 0,
            rsvd1: 0,
            nsid: 0xFFFF_FFFF,
            cdw2: 0,
            cdw3: 0,
            metadata: 0,
            addr: data.as_mut_ptr() as u64,
            metadata_len: 0,
            data_len: 512,
            cdw10: 0x02 | (127u32 << 16),
            cdw11: 0,
            cdw12: 0,
            cdw13: 0,
            cdw14: 0,
            cdw15: 0,
            timeout_ms: 3000,
            result: 0,
        };
        let rc = unsafe { ioctl(file.as_raw_fd(), NVME_IOCTL_ADMIN_CMD, &mut cmd) };
        if rc == 0 {
            Some(data)
        } else {
            None
        }
    }

    #[repr(C)]
    struct SgIoHdr {
        interface_id: i32,
        dxfer_direction: i32,
        cmd_len: u8,
        mx_sb_len: u8,
        iovec_count: u16,
        dxfer_len: u32,
        dxferp: *mut u8,
        cmdp: *const u8,
        sbp: *mut u8,
        timeout: u32,
        flags: u32,
        pack_id: i32,
        usr_ptr: *mut u8,
        status: u8,
        masked_status: u8,
        msg_status: u8,
        sb_len_wr: u8,
        host_status: u16,
        driver_status: u16,
        resid: i32,
        duration: u32,
        info: u32,
    }

    /// Issue SCSI ATA PASS-THROUGH(16) `SMART READ DATA` (0xB0 / feature 0xD0) on `/dev/sdX`.
    pub fn read_ata_smart_via_sg_io(dev_path: &str) -> Option<[u8; 512]> {
        let file = OpenOptions::new().read(true).open(dev_path).ok()?;
        let mut data = [0u8; 512];
        let mut sense = [0u8; 32];
        // ATA PASS-THROUGH(16):
        // byte 0: 0x85 (ATA PASS-THROUGH 16)
        // byte 1: 0x08 (protocol = PIO Data-In = 4 << 1)
        // byte 2: 0x0e (t_dir=1 from-dev, byte_block=1 blocks, t_length=2 sector_count)
        // byte 4: 0xD0 (SMART READ DATA feature)
        // byte 6: 0x01 (sector count = 1)
        // byte 10: 0x4F (LBA mid / SMART cyl low)
        // byte 12: 0xC2 (LBA high / SMART cyl high)
        // byte 14: 0xB0 (ATA SMART command)
        let cdb: [u8; 16] = [
            0x85, 0x08, 0x0e, 0x00, 0xD0, 0x00, 0x01, 0x00, 0x00, 0x00, 0x4F, 0x00, 0xC2, 0x00,
            0xB0, 0x00,
        ];
        let mut hdr = SgIoHdr {
            interface_id: b'S' as i32,
            dxfer_direction: SG_DXFER_FROM_DEV,
            cmd_len: 16,
            mx_sb_len: sense.len() as u8,
            iovec_count: 0,
            dxfer_len: 512,
            dxferp: data.as_mut_ptr(),
            cmdp: cdb.as_ptr(),
            sbp: sense.as_mut_ptr(),
            timeout: 5000,
            flags: 0,
            pack_id: 0,
            usr_ptr: std::ptr::null_mut(),
            status: 0,
            masked_status: 0,
            msg_status: 0,
            sb_len_wr: 0,
            host_status: 0,
            driver_status: 0,
            resid: 0,
            duration: 0,
            info: 0,
        };
        let rc = unsafe { ioctl(file.as_raw_fd(), SG_IO, &mut hdr) };
        if rc == 0 && hdr.status == 0 && hdr.host_status == 0 {
            Some(data)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nvme_smart_log() {
        let mut buf = [0u8; 512];
        buf[0] = 0; // critical_warning = OK
        let temp_k: u16 = 315; // 42 C
        buf[1..3].copy_from_slice(&temp_k.to_le_bytes());
        buf[5] = 4; // 4% used -> 96% lifespan
        buf[128..144].copy_from_slice(&1250u128.to_le_bytes());
        buf[160..176].copy_from_slice(&0u128.to_le_bytes());

        let s = parse_nvme_smart_log(&buf);
        assert_eq!(s.temp_c, Some(42.0));
        assert_eq!(s.lifespan_pct, Some(96.0));
        assert_eq!(s.power_on_hours, Some(1250));
        assert_eq!(s.io_errors, Some(0));
        assert_eq!(s.health_status.as_deref(), Some("Healthy"));
    }

    #[test]
    fn parses_ata_smart_ssd_and_hdd() {
        // SSD with temp 194 = 38C, attr 231 (life left) = 93%, attr 9 = 4120h, attr 5 = 0
        let mut ssd = [0u8; 512];
        // Attr 0 at offset 2: ID 5 (reallocated = 0)
        ssd[2] = 5;
        ssd[2 + 3] = 100;
        // Attr 1 at offset 14: ID 9 (power-on hours = 4120)
        ssd[14] = 9;
        ssd[14 + 5..14 + 9].copy_from_slice(&4120u32.to_le_bytes());
        // Attr 2 at offset 26: ID 194 (temp = 38C)
        ssd[26] = 194;
        ssd[26 + 5] = 38;
        // Attr 3 at offset 38: ID 231 (SSD life left = 93)
        ssd[38] = 231;
        ssd[38 + 3] = 93;

        let s = parse_ata_smart_data(&ssd);
        assert_eq!(s.temp_c, Some(38.0));
        assert_eq!(s.lifespan_pct, Some(93.0));
        assert_eq!(s.power_on_hours, Some(4120));
        assert_eq!(s.io_errors, Some(0));
        assert_eq!(s.health_status.as_deref(), Some("Healthy"));

        // Mechanical HDD with historical attr 187 = 18 (Reported_Uncorrect) and 0 active bad sectors -> 100% Healthy, 0 I/O errors
        let mut hdd = [0u8; 512];
        hdd[2] = 5;
        hdd[2 + 3] = 100;
        hdd[14] = 187;
        hdd[14 + 5..14 + 7].copy_from_slice(&18u16.to_le_bytes());
        hdd[26] = 194;
        hdd[26 + 5] = 35;
        let h = parse_ata_smart_data(&hdd);
        assert_eq!(h.temp_c, Some(35.0));
        assert_eq!(h.lifespan_pct, Some(100.0));
        assert_eq!(h.io_errors, Some(0));
        assert_eq!(h.health_status.as_deref(), Some("Healthy"));
    }
}
