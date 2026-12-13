//! バッテリー情報の取得。
//!
//! `powercfg /batteryreport` と同じく、バッテリーデバイスに対して
//! IOCTL_BATTERY_QUERY_INFORMATION / IOCTL_BATTERY_QUERY_STATUS を発行して
//! 設計容量・満充電容量・サイクル数などを読み取る。管理者権限は不要。

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{addr_of, null, null_mut};

use windows_sys::core::GUID;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
    SetupDiGetDeviceInterfaceDetailW, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT,
    SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, GENERIC_READ, GENERIC_WRITE, HANDLE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows_sys::Win32::System::IO::DeviceIoControl;

// ---- Windows SDK (batclass.h / devguid.h) の定義 ----

const GUID_DEVCLASS_BATTERY: GUID = GUID::from_u128(0x72631e54_78a4_11d0_bcf7_00aa00b7b32a);

// CTL_CODE(FILE_DEVICE_BATTERY=0x29, func, METHOD_BUFFERED, FILE_READ_ACCESS)
const IOCTL_BATTERY_QUERY_TAG: u32 = 0x0029_4040;
const IOCTL_BATTERY_QUERY_INFORMATION: u32 = 0x0029_4044;
const IOCTL_BATTERY_QUERY_STATUS: u32 = 0x0029_404C;

// BATTERY_QUERY_INFORMATION_LEVEL
const LEVEL_INFORMATION: i32 = 0;
const LEVEL_TEMPERATURE: i32 = 2;
const LEVEL_DEVICE_NAME: i32 = 4;
const LEVEL_MANUFACTURE_DATE: i32 = 5;
const LEVEL_MANUFACTURE_NAME: i32 = 6;
const LEVEL_UNIQUE_ID: i32 = 7;
const LEVEL_SERIAL_NUMBER: i32 = 8;

pub const POWER_ON_LINE: u32 = 0x1;
pub const POWER_CHARGING: u32 = 0x4;
pub const POWER_CRITICAL: u32 = 0x8;

const CAPACITY_RELATIVE: u32 = 0x4000_0000;
const UNKNOWN_U32: u32 = 0xFFFF_FFFF;
const UNKNOWN_RATE: i32 = i32::MIN; // 0x80000000

#[repr(C)]
struct BatteryQueryInformation {
    battery_tag: u32,
    information_level: i32,
    at_rate: i32,
}

#[repr(C)]
#[derive(Default)]
struct RawBatteryInformation {
    capabilities: u32,
    technology: u8,
    reserved: [u8; 3],
    chemistry: [u8; 4],
    designed_capacity: u32,
    full_charged_capacity: u32,
    default_alert1: u32,
    default_alert2: u32,
    critical_bias: u32,
    cycle_count: u32,
}

#[repr(C)]
struct BatteryWaitStatus {
    battery_tag: u32,
    timeout: u32,
    power_state: u32,
    low_capacity: u32,
    high_capacity: u32,
}

#[repr(C)]
#[derive(Default)]
struct RawBatteryStatus {
    power_state: u32,
    capacity: u32,
    voltage: u32,
    rate: i32,
}

#[repr(C)]
#[derive(Default)]
struct RawManufactureDate {
    day: u8,
    month: u8,
    year: u16,
}

// ---- 公開データ型 ----

/// 1 個のバッテリーの情報
#[derive(Clone, Debug, Default)]
pub struct BatteryInfo {
    pub device_name: String,
    pub manufacturer: String,
    pub serial_number: String,
    pub unique_id: String,
    pub chemistry: String,
    pub rechargeable: bool,
    /// true の場合、容量は mWh ではなく相対値
    pub relative_capacity: bool,
    pub manufacture_date: Option<(u16, u8, u8)>,
    pub designed_capacity: u32,
    pub full_charged_capacity: u32,
    pub cycle_count: u32,
    pub remaining_capacity: Option<u32>,
    pub voltage_mv: Option<u32>,
    pub rate_mw: Option<i32>,
    pub power_state: u32,
    pub temperature_c: Option<f32>,
}

impl BatteryInfo {
    /// 設計容量に対する現在の最大容量 (%)
    pub fn health_percent(&self) -> Option<f64> {
        if self.designed_capacity > 0 && self.full_charged_capacity > 0 {
            Some(self.full_charged_capacity as f64 * 100.0 / self.designed_capacity as f64)
        } else {
            None
        }
    }

    pub fn unit(&self) -> &'static str {
        if self.relative_capacity {
            "(相対値)"
        } else {
            "mWh"
        }
    }

    pub fn chemistry_label(&self) -> String {
        let code = self.chemistry.trim();
        let name = match code.to_ascii_uppercase().as_str() {
            "LION" | "LI-I" | "LI I" | "LIION" => "リチウムイオン",
            "LIP" | "LIPO" | "LI-P" => "リチウムポリマー",
            "PBAC" => "鉛蓄電池",
            "NICD" => "ニッケル・カドミウム",
            "NIMH" => "ニッケル水素",
            "NIZN" => "ニッケル亜鉛",
            "RAM" => "充電式アルカリ",
            "" => return "不明".into(),
            _ => return code.to_string(),
        };
        format!("{name} ({code})")
    }
}

/// GetSystemPowerStatus の結果
#[derive(Clone, Debug, Default)]
pub struct SystemPower {
    pub ac_online: Option<bool>,
    pub percent: Option<u8>,
    pub life_time_sec: Option<u32>,
    pub battery_saver: bool,
}

/// ある時点でのバッテリー情報一式
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub batteries: Vec<BatteryInfo>,
    pub system: SystemPower,
    pub updated_at: String,
}

impl Snapshot {
    pub fn total_designed(&self) -> u64 {
        self.batteries.iter().map(|b| b.designed_capacity as u64).sum()
    }

    pub fn total_full(&self) -> u64 {
        self.batteries.iter().map(|b| b.full_charged_capacity as u64).sum()
    }

    pub fn total_remaining(&self) -> Option<u64> {
        let mut sum = 0u64;
        for b in &self.batteries {
            sum += b.remaining_capacity? as u64;
        }
        Some(sum)
    }

    pub fn total_cycles(&self) -> u32 {
        self.batteries.iter().map(|b| b.cycle_count).sum()
    }

    pub fn unit(&self) -> &'static str {
        self.batteries.first().map(|b| b.unit()).unwrap_or("mWh")
    }

    /// 全バッテリー合計の健全性 (満充電容量 / 設計容量)
    pub fn health_percent(&self) -> Option<f64> {
        let d = self.total_designed();
        let f = self.total_full();
        (d > 0 && f > 0).then(|| f as f64 * 100.0 / d as f64)
    }

    /// 現在の充電率。タスクバーの表示と揃えるため GetSystemPowerStatus を優先する
    pub fn charge_percent(&self) -> Option<f64> {
        if let Some(p) = self.system.percent {
            return Some(p as f64);
        }
        let full = self.total_full();
        let rem = self.total_remaining()?;
        (full > 0).then(|| (rem as f64 * 100.0 / full as f64).min(100.0))
    }

    pub fn is_charging(&self) -> bool {
        self.batteries.iter().any(|b| b.power_state & POWER_CHARGING != 0)
    }

    pub fn ac_online(&self) -> bool {
        self.system.ac_online == Some(true)
            || self.batteries.iter().any(|b| b.power_state & POWER_ON_LINE != 0)
    }

    pub fn total_rate_mw(&self) -> Option<i32> {
        let mut sum = 0i32;
        for b in &self.batteries {
            sum = sum.saturating_add(b.rate_mw?);
        }
        Some(sum)
    }

    pub fn status_text(&self) -> &'static str {
        if self.is_charging() {
            "充電中"
        } else if self.ac_online() {
            if self.charge_percent().map_or(false, |p| p >= 99.5) {
                "AC 接続中・満充電"
            } else {
                "AC 接続中 (充電していません)"
            }
        } else if self.batteries.iter().any(|b| b.power_state & POWER_CRITICAL != 0) {
            "放電中 (残量わずか)"
        } else {
            "バッテリー駆動中"
        }
    }

    /// 残り時間 / 満充電までの時間
    pub fn time_text(&self) -> Option<String> {
        if self.is_charging() {
            let rate = self.total_rate_mw()?;
            let rem = self.total_remaining()?;
            let full = self.total_full();
            if rate <= 0 || full <= rem || self.unit() != "mWh" {
                return None;
            }
            let secs = ((full - rem) as f64 / rate as f64 * 3600.0) as u32;
            Some(format!("満充電まで 約 {}", fmt_duration(secs)))
        } else if !self.ac_online() {
            if let Some(secs) = self.system.life_time_sec {
                return Some(format!("残り 約 {}", fmt_duration(secs)));
            }
            let rate = self.total_rate_mw()?;
            let rem = self.total_remaining()?;
            if rate >= 0 || self.unit() != "mWh" {
                return None;
            }
            let secs = (rem as f64 / (-rate) as f64 * 3600.0) as u32;
            Some(format!("残り 約 {}", fmt_duration(secs)))
        } else {
            None
        }
    }
}

pub fn fmt_duration(secs: u32) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    if h > 0 {
        format!("{h}時間{m:02}分")
    } else {
        format!("{m}分")
    }
}

// ---- 取得処理 ----

pub fn take_snapshot() -> Result<Snapshot, String> {
    let system = read_system_power();
    let batteries = read_batteries()?;
    if batteries.is_empty() {
        return Err("バッテリーが見つかりませんでした".into());
    }
    Ok(Snapshot {
        batteries,
        system,
        updated_at: crate::win::local_time_string(),
    })
}

pub fn read_system_power() -> SystemPower {
    unsafe {
        let mut s: SYSTEM_POWER_STATUS = zeroed();
        if GetSystemPowerStatus(&mut s) == 0 {
            return SystemPower::default();
        }
        SystemPower {
            ac_online: match s.ACLineStatus {
                0 => Some(false),
                1 => Some(true),
                _ => None,
            },
            percent: (s.BatteryLifePercent <= 100 && s.BatteryFlag != 128)
                .then_some(s.BatteryLifePercent),
            life_time_sec: (s.BatteryLifeTime != UNKNOWN_U32).then_some(s.BatteryLifeTime),
            battery_saver: s.SystemStatusFlag == 1,
        }
    }
}

pub fn read_batteries() -> Result<Vec<BatteryInfo>, String> {
    let mut out = Vec::new();
    let mut last_err = None;
    unsafe {
        let hdev = SetupDiGetClassDevsW(
            &GUID_DEVCLASS_BATTERY,
            null(),
            null_mut(),
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        );
        if hdev as isize == -1 {
            return Err(format!(
                "バッテリーデバイスを列挙できませんでした (エラー {})",
                GetLastError()
            ));
        }

        for idx in 0..32u32 {
            let mut did: SP_DEVICE_INTERFACE_DATA = zeroed();
            did.cbSize = size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
            if SetupDiEnumDeviceInterfaces(hdev, null(), &GUID_DEVCLASS_BATTERY, idx, &mut did)
                == 0
            {
                break; // ERROR_NO_MORE_ITEMS
            }

            let mut required = 0u32;
            SetupDiGetDeviceInterfaceDetailW(hdev, &did, null_mut(), 0, &mut required, null_mut());
            if required == 0 {
                continue;
            }
            // 8 バイト境界に揃えたバッファ
            let mut buf = vec![0u64; (required as usize).div_ceil(8)];
            let detail = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
            (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            if SetupDiGetDeviceInterfaceDetailW(
                hdev,
                &did,
                detail,
                required,
                null_mut(),
                null_mut(),
            ) == 0
            {
                continue;
            }
            let path = addr_of!((*detail).DevicePath) as *const u16;
            match query_battery(path) {
                Ok(Some(info)) => out.push(info),
                Ok(None) => {}
                Err(e) => last_err = Some(e),
            }
        }
        SetupDiDestroyDeviceInfoList(hdev);
    }
    match (out.is_empty(), last_err) {
        (true, Some(e)) => Err(e),
        _ => Ok(out),
    }
}

struct HandleGuard(HANDLE);
impl Drop for HandleGuard {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

unsafe fn ioctl<I, O>(h: HANDLE, code: u32, input: &I, output: &mut O) -> Option<u32> {
    let mut returned = 0u32;
    let ok = DeviceIoControl(
        h,
        code,
        input as *const I as *const c_void,
        size_of::<I>() as u32,
        output as *mut O as *mut c_void,
        size_of::<O>() as u32,
        &mut returned,
        null_mut(),
    );
    (ok != 0).then_some(returned)
}

fn query(tag: u32, level: i32) -> BatteryQueryInformation {
    BatteryQueryInformation {
        battery_tag: tag,
        information_level: level,
        at_rate: 0,
    }
}

unsafe fn query_string(h: HANDLE, tag: u32, level: i32) -> String {
    let mut buf = [0u16; 256];
    match ioctl(h, IOCTL_BATTERY_QUERY_INFORMATION, &query(tag, level), &mut buf) {
        Some(bytes) => {
            let n = (bytes as usize / 2).min(buf.len());
            let s = &buf[..n];
            let end = s.iter().position(|&c| c == 0).unwrap_or(n);
            String::from_utf16_lossy(&s[..end]).trim().to_string()
        }
        None => String::new(),
    }
}

unsafe fn query_battery(path: *const u16) -> Result<Option<BatteryInfo>, String> {
    let h = CreateFileW(
        path,
        GENERIC_READ | GENERIC_WRITE,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
        null(),
        OPEN_EXISTING,
        FILE_ATTRIBUTE_NORMAL,
        null_mut(),
    );
    if h as isize == -1 {
        return Err(format!(
            "バッテリーデバイスを開けませんでした (エラー {})",
            GetLastError()
        ));
    }
    let _guard = HandleGuard(h);

    let wait: u32 = 0;
    let mut tag: u32 = 0;
    if ioctl(h, IOCTL_BATTERY_QUERY_TAG, &wait, &mut tag).is_none() || tag == 0 {
        return Ok(None); // スロットにバッテリーが無い
    }

    let mut bi = RawBatteryInformation::default();
    if ioctl(h, IOCTL_BATTERY_QUERY_INFORMATION, &query(tag, LEVEL_INFORMATION), &mut bi)
        .is_none()
    {
        return Err(format!(
            "バッテリー情報を取得できませんでした (エラー {})",
            GetLastError()
        ));
    }

    let mut info = BatteryInfo {
        device_name: query_string(h, tag, LEVEL_DEVICE_NAME),
        manufacturer: query_string(h, tag, LEVEL_MANUFACTURE_NAME),
        serial_number: query_string(h, tag, LEVEL_SERIAL_NUMBER),
        unique_id: query_string(h, tag, LEVEL_UNIQUE_ID),
        chemistry: String::from_utf8_lossy(&bi.chemistry)
            .trim_matches(char::from(0))
            .trim()
            .to_string(),
        rechargeable: bi.technology == 1,
        relative_capacity: bi.capabilities & CAPACITY_RELATIVE != 0,
        designed_capacity: bi.designed_capacity,
        full_charged_capacity: bi.full_charged_capacity,
        cycle_count: bi.cycle_count,
        ..Default::default()
    };

    let mut date = RawManufactureDate::default();
    if ioctl(h, IOCTL_BATTERY_QUERY_INFORMATION, &query(tag, LEVEL_MANUFACTURE_DATE), &mut date)
        .is_some()
        && date.year > 0
    {
        info.manufacture_date = Some((date.year, date.month, date.day));
    }

    let mut temp: u32 = 0;
    if ioctl(h, IOCTL_BATTERY_QUERY_INFORMATION, &query(tag, LEVEL_TEMPERATURE), &mut temp)
        .is_some()
        && temp > 0
    {
        // 単位は 0.1 K
        info.temperature_c = Some(temp as f32 / 10.0 - 273.15);
    }

    let ws = BatteryWaitStatus {
        battery_tag: tag,
        timeout: 0,
        power_state: 0,
        low_capacity: 0,
        high_capacity: 0,
    };
    let mut st = RawBatteryStatus::default();
    if ioctl(h, IOCTL_BATTERY_QUERY_STATUS, &ws, &mut st).is_some() {
        info.power_state = st.power_state;
        info.remaining_capacity = (st.capacity != UNKNOWN_U32).then_some(st.capacity);
        info.voltage_mv = (st.voltage != UNKNOWN_U32 && st.voltage > 0).then_some(st.voltage);
        info.rate_mw = (st.rate != UNKNOWN_RATE).then_some(st.rate);
    }

    Ok(Some(info))
}
