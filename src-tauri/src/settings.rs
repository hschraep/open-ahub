use serde::{Deserialize, Serialize};
use crate::hid::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub profile: u8,
    pub polling_hz: u16,
    pub polling_code: u8,
    pub scan_index: u8,
    pub scan_hz: u16,
    pub lod_index: u8,
    pub lod_mm: f32,
    pub motion_sync: bool,
    pub dpi_x: Vec<u16>,
    pub dpi_y: Vec<u16>,
    pub dpi_count: u8,
    pub active_stage: u8,
    pub debounce_press: u8,
    pub debounce_release: u8,
    pub sleep_minutes: u8,
    pub sensor_angle: i8,
    pub linear_correction: bool,
    pub ripple_correction: bool,
    pub glass_mode: bool,
    pub rf_strategy: u8,
    pub low_battery_led: bool,
    pub rf_protocol: u8,
    pub sensor_mode: Option<String>,
    pub allowed_sensor_modes: Vec<String>,
}

fn base(profile: u8) -> u32 {
    PROFILE_BASE + profile as u32 * PROFILE_STEP
}

fn u16le(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}

pub fn read_settings(dev: &RapooDevice, profile: u8) -> Result<Settings, String> {
    let b = base(profile);

    let perf = dev.read_eeprom(b + OFF_POLLING, 8)?;
    let sensor = dev.read_eeprom(b + OFF_LOD, 4)?;
    let dpi_raw = dev.read_eeprom(b + OFF_DPI_X, 16)?;
    let active_raw = dev.read_eeprom(b + OFF_DPI_ACTIVE, 2)?;
    let timing = dev.read_eeprom(b + OFF_DEBOUNCE_PRESS, 8)?;
    let extra = dev.read_eeprom(b + OFF_RF_STRATEGY, 4)?;
    let dpi_y_raw = dev.read_eeprom(b + OFF_DPI_Y, 16)?;
    let global = dev.read_eeprom(OFF_RF_PROTOCOL, 4)?;
    let sensor_mode_raw = dev.read_eeprom(b + OFF_SENSOR_MODE, 7)?;

    let polling_code = perf[0];
    let scan_index = perf[1];
    let lod_index = sensor[0];
    let motion_sync = sensor[1] == 1;

    let mut dpi_x = Vec::with_capacity(7);
    for i in 0..7 {
        dpi_x.push(u16le(&dpi_raw[i * 2..]));
    }
    let mut dpi_y = Vec::with_capacity(7);
    for i in 0..7 {
        dpi_y.push(u16le(&dpi_y_raw[i * 2..]));
    }

    let mut dpi_count = 0u8;
    for &d in &dpi_x {
        if d > 0 && d != 0xFFFF {
            dpi_count += 1;
        }
    }

    let pol_hz = polling_code_to_hz(polling_code);
    // Preset values are stored per polling slot (125,250,500,1K,2K,4K,8K Hz).
    let slot = match pol_hz {
        125 => 0, 250 => 1, 500 => 2, 1000 => 3, 2000 => 4, 4000 => 5, 8000 => 6, _ => 3,
    };
    let mode_idx = sensor_mode_raw.get(slot).copied().unwrap_or(1) as usize;
    let allowed = allowed_sensor_modes(polling_code);
    let sensor_mode = SENSOR_MODES.get(mode_idx).map(|s| s.to_string());

    Ok(Settings {
        profile,
        polling_hz: pol_hz,
        polling_code,
        scan_index,
        scan_hz: scan_index_to_hz(scan_index),
        lod_index,
        lod_mm: lod_index_to_mm(lod_index),
        motion_sync,
        dpi_x,
        dpi_y,
        dpi_count,
        active_stage: active_raw[0],
        debounce_press: timing[0],
        debounce_release: timing[1],
        sleep_minutes: timing[2],
        sensor_angle: timing[4] as i8,
        linear_correction: timing[3] & 0x01 != 0,
        ripple_correction: timing[3] & 0x02 != 0,
        glass_mode: timing[5] == 1,
        rf_strategy: extra[0],
        low_battery_led: extra[1] == 1,
        rf_protocol: global[0],
        sensor_mode,
        allowed_sensor_modes: allowed
            .iter()
            .map(|&i| SENSOR_MODES[i].to_string())
            .collect(),
    })
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "key", content = "value")]
pub enum SettingValue {
    PollingHz(u16),
    ScanIndex(u8),
    LodIndex(u8),
    MotionSync(bool),
    DpiStages(Vec<u16>),
    ActiveStage(u8),
    DebouncePress(u8),
    DebounceRelease(u8),
    SleepMinutes(u8),
    SensorAngle(i8),
    LinearCorrection(bool),
    RippleCorrection(bool),
    GlassMode(bool),
    RfStrategy(u8),
    LowBatteryLed(bool),
    RfProtocol(u8),
    SensorMode(String),
}

pub fn apply_setting(
    dev: &RapooDevice,
    profile: u8,
    current: &Settings,
    value: &SettingValue,
) -> Result<(), String> {
    let b = base(profile);

    match value {
        SettingValue::PollingHz(hz) => {
            let code = hz_to_polling_code(*hz)
                .ok_or_else(|| format!("Invalid polling rate: {} Hz", hz))?;
            dev.write_eeprom(b + OFF_POLLING, &[code])?;
        }
        SettingValue::ScanIndex(idx) => {
            if !(*idx >= 3 && *idx <= 6) {
                return Err("Key-scan index must be 3..6".into());
            }
            dev.write_eeprom(b + OFF_SCAN_RATE, &[*idx])?;
        }
        SettingValue::LodIndex(idx) => {
            if !(*idx >= 1 && *idx <= 11) {
                return Err("LOD index must be 1..11".into());
            }
            dev.write_eeprom(b + OFF_LOD, &[*idx])?;
        }
        SettingValue::MotionSync(on) => {
            dev.write_eeprom(b + OFF_MOTION_SYNC, &[if *on { 1 } else { 0 }])?;
        }
        SettingValue::DpiStages(stages) => {
            if stages.len() != 7 {
                return Err("Exactly 7 DPI stages required".into());
            }
            for (i, &dpi) in stages.iter().enumerate() {
                if dpi > 26000 {
                    return Err(format!("DPI stage {} above 26000 (PAW3398)", i + 1));
                }
            }
            let mut x = Vec::with_capacity(14);
            let mut y = Vec::with_capacity(14);
            for &dpi in stages {
                x.extend_from_slice(&dpi.to_le_bytes());
                y.extend_from_slice(&dpi.to_le_bytes());
            }
            dev.write_eeprom(b + OFF_DPI_X, &x)?;
            dev.write_eeprom(b + OFF_DPI_Y, &y)?;
            let count = stages.iter().filter(|&&d| d > 0).count().saturating_sub(1) as u8;
            dev.write_eeprom(b + OFF_DPI_ENABLE, &[count])?;
        }
        SettingValue::ActiveStage(stage) => {
            if *stage > 6 {
                return Err("Active stage must be 0..6".into());
            }
            dev.write_eeprom(b + OFF_DPI_ACTIVE, &[*stage, 0, 0, 0])?;
        }
        SettingValue::DebouncePress(ms) => {
            if *ms > 32 {
                return Err("Debounce max 32 ms".into());
            }
            dev.write_eeprom(b + OFF_DEBOUNCE_PRESS, &[*ms])?;
        }
        SettingValue::DebounceRelease(ms) => {
            if *ms > 32 {
                return Err("Debounce max 32 ms".into());
            }
            dev.write_eeprom(b + OFF_DEBOUNCE_RELEASE, &[*ms])?;
        }
        SettingValue::SleepMinutes(min) => {
            // Official AHUB range: 2..=120 minutes; 255 = "No Sleep"
            // (the device then never powers down the radio).
            if *min != 255 && !(*min >= 2 && *min <= 120) {
                return Err("Sleep minutes must be 2..120 (or 255 = No Sleep)".into());
            }
            dev.write_eeprom(b + OFF_SLEEP, &[*min])?;
        }
        SettingValue::SensorAngle(angle) => {
            if !(-30..=30).contains(angle) {
                return Err("Angle must be -30..30".into());
            }
            dev.write_eeprom(b + OFF_ANGLE, &[*angle as u8])?;
        }
        SettingValue::LinearCorrection(on) => {
            let flags = (current.linear_correction as u8)
                | ((current.ripple_correction as u8) << 1);
            let new_flags = if *on { flags | 1 } else { flags & !1 };
            dev.write_eeprom(b + OFF_FLAGS, &[new_flags])?;
        }
        SettingValue::RippleCorrection(on) => {
            let flags = (current.linear_correction as u8)
                | ((current.ripple_correction as u8) << 1);
            let new_flags = if *on { flags | 2 } else { flags & !2 };
            dev.write_eeprom(b + OFF_FLAGS, &[new_flags])?;
        }
        SettingValue::GlassMode(on) => {
            dev.write_eeprom(b + OFF_GLASS, &[if *on { 1 } else { 0 }])?;
        }
        SettingValue::RfStrategy(v) => {
            if *v > 1 {
                return Err("RF strategy only 0 or 1".into());
            }
            dev.write_eeprom(b + OFF_RF_STRATEGY, &[*v])?;
        }
        SettingValue::LowBatteryLed(on) => {
            dev.write_eeprom(b + OFF_LOW_BATT_LED, &[if *on { 1 } else { 0 }])?;
        }
        SettingValue::RfProtocol(v) => {
            if *v != 0 && *v != 2 {
                return Err("RF protocol only 0 (Turbo) or 2 (Initial)".into());
            }
            dev.write_eeprom(OFF_RF_PROTOCOL, &[*v])?;
        }
        SettingValue::SensorMode(name) => {
            let idx = SENSOR_MODES
                .iter()
                .position(|m| m.eq_ignore_ascii_case(name))
                .ok_or_else(|| format!("Unknown sensor mode: {}", name))?;
            let allowed = allowed_sensor_modes(current.polling_code);
            if !allowed.contains(&idx) {
                return Err(format!(
                    "Mode '{}' not allowed at {} Hz",
                    name, current.polling_hz
                ));
            }
            let mut modes = dev.read_eeprom(b + OFF_SENSOR_MODE, 7)?;
            let slot = match current.polling_hz {
                125 => 0, 250 => 1, 500 => 2, 1000 => 3, 2000 => 4, 4000 => 5, 8000 => 6, _ => 3,
            };
            modes[slot] = idx as u8;
            dev.write_eeprom(b + OFF_SENSOR_MODE, &modes)?;
        }
    }
    Ok(())
}