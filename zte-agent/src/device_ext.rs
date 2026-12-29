use std::collections::HashMap;
use std::fs;

use serde_json::{json, Map, Value};

use crate::cache;
use crate::handlers::AppState;
use crate::ubus;

pub fn device_thermal(_state: &AppState) -> (u16, Value) {
    match read_thermal_zones(std::path::Path::new("/sys/class/thermal")) {
        Ok(sensors) => {
            // Keep the legacy field for older clients, now using the hottest CPU zone.
            let cpu = sensors.iter()
                .filter(|s| s["name"].as_str().is_some_and(|n| n.starts_with("cpuss-")))
                .filter_map(|s| s["temperature_c"].as_f64())
                .reduce(f64::max);
            // A single device reading should represent the hottest valid physical zone,
            // rather than implying that one CPU sensor describes the whole router.
            let device = hottest_temperature(&sensors);
            (200, json!({"ok": true, "data": {
                "device_temp": device,
                "cpuss_temp": cpu,
                "sensors": sensors,
            }}))
        }
        Err(e) => (503, json!({"ok": false, "error": e.to_string()})),
    }
}

fn hottest_temperature(sensors: &[Value]) -> Option<f64> {
    sensors
        .iter()
        .filter_map(|sensor| sensor["temperature_c"].as_f64())
        .reduce(f64::max)
}

fn read_thermal_zones(base: &std::path::Path) -> std::io::Result<Vec<Value>> {
    let mut zones: Vec<_> = fs::read_dir(base)?.filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().starts_with("thermal_zone"))
        .collect();
    zones.sort_by_key(|e| e.file_name().to_string_lossy()
        .trim_start_matches("thermal_zone").parse::<u32>().unwrap_or(u32::MAX));
    Ok(zones.into_iter().filter_map(|zone| {
        let name = fs::read_to_string(zone.path().join("type")).ok()?;
        let name = name.trim();
        // zeroc is a reference zone, not a physical temperature sensor.
        if name.is_empty() || name == "zeroc" { return None; }
        let raw = fs::read_to_string(zone.path().join("temp")).ok()
            .and_then(|v| v.trim().parse::<i64>().ok());
        // Observed disconnected sensors return -273000 or -40960 millidegrees.
        let temperature = raw.filter(|v| (-40000..=150000).contains(v))
            .map(|v| v as f64 / 1000.0);
        Some(json!({"id": zone.file_name().to_string_lossy(), "name": name,
            "temperature_c": temperature}))
    }).collect())
}


pub fn device_charger(state: &AppState) -> (u16, Value) {
    match state.cache.charger_list(cache::CHARGER_TTL) {
        Ok(data) => (200, json!({"ok": true, "data": data})),
        Err(e) => (503, json!({"ok": false, "error": e})),
    }
}

/// `ubus call system info` without the fork: the same numbers procd takes
/// from `sysinfo(2)` and `/proc/meminfo`, in the same shape. Falls back to
/// the CLI only if `/proc` cannot be read or parsed.
pub fn device_system(_state: &AppState) -> (u16, Value) {
    let read = |path: &str| fs::read_to_string(path).ok();
    let synthesized = read("/proc/uptime")
        .zip(read("/proc/loadavg"))
        .zip(read("/proc/meminfo"))
        .and_then(|((uptime, loadavg), meminfo)| {
            system_info_from_proc(&uptime, &loadavg, &meminfo, local_epoch_now())
        });
    let result = match synthesized {
        Some(data) => Ok(data),
        None => ubus::call("system", "info", Some("{}")),
    };
    match result {
        Ok(data) => (200, json!({"ok": true, "data": data})),
        Err(e) => (503, json!({"ok": false, "error": e})),
    }
}

/// Build procd's `system info` reply from `/proc/uptime`, `/proc/loadavg` and
/// `/proc/meminfo` text. `localtime` is `time(NULL) + tm_gmtoff`, as procd
/// reports it.
///
/// - `uptime`: `sysinfo(2)` rounds a fractional second up, so `203076.12`
///   reports as 203077.
/// - `load`: `sysinfo` exposes the averages as fixed point x65536; the text
///   file has two decimals, so the integers are the nearest representable.
/// - memory and swap: kB fields x1024, the same kernel counters `sysinfo`
///   returns (`Shmem` is `sharedram`, `Buffers` is `bufferram`).
fn system_info_from_proc(
    uptime: &str,
    loadavg: &str,
    meminfo: &str,
    localtime: u64,
) -> Option<Value> {
    let (secs, frac) = uptime.split_whitespace().next()?.split_once('.')?;
    let uptime = secs.parse::<u64>().ok()? + u64::from(frac.bytes().any(|b| b != b'0'));

    let load = loadavg
        .split_whitespace()
        .take(3)
        .map(|s| s.parse::<f64>().ok().map(|f| (f * 65536.0).round() as u64))
        .collect::<Option<Vec<u64>>>()?;
    if load.len() != 3 {
        return None;
    }

    let mem = |key: &str| -> Option<u64> {
        meminfo.lines().find_map(|line| {
            let (name, rest) = line.split_once(':')?;
            if name != key {
                return None;
            }
            rest.split_whitespace()
                .next()?
                .parse::<u64>()
                .ok()?
                .checked_mul(1024)
        })
    };

    Some(json!({
        "localtime": localtime,
        "uptime": uptime,
        "load": load,
        "memory": {
            "total": mem("MemTotal")?,
            "free": mem("MemFree")?,
            "shared": mem("Shmem")?,
            "buffered": mem("Buffers")?,
            "available": mem("MemAvailable")?,
            "cached": mem("Cached")?,
        },
        "swap": {
            "total": mem("SwapTotal")?,
            "free": mem("SwapFree")?,
        },
    }))
}

/// `time(NULL) + tm_gmtoff`: seconds since the epoch shifted into the local
/// zone, which is what procd's `localtime` field carries. `time_t` and
/// `c_long` are both `i64` on every LP64 target this crate builds for.
fn local_epoch_now() -> u64 {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    let gmtoff = if unsafe { libc::localtime_r(&now, &mut tm) }.is_null() {
        0
    } else {
        tm.tm_gmtoff
    };
    (now + gmtoff).max(0) as u64
}

/// B31 上观察到的 thermal zone 编号；固件换版重编号时用硬件名兜底。
const KNOWN_ZONES: &[(&str, u32)] = &[
    ("cpu_0", 16),
    ("cpu_1", 17),
    ("cpu_2", 18),
    ("cpu_3", 19),
    ("modem", 22),     // mdmq6-0
    ("modem_ss0", 24), // mdmss-0
    ("modem_ss1", 25), // mdmss-1
    ("modem_ss2", 26), // mdmss-2
    ("battery", 39),
    ("usb", 38),
    ("eth_phy", 20), // ethphy-0
    ("pmic", 28),    // pmx75_tz
    ("xo_therm", 35), // 晶振（环境温度代理）
    ("pa", 0),       // sdr0_pa
    ("sdr", 1),      // sdr0
];

/// 把硬件传感器名映射到面板使用的键（先匹配 `sdr0_pa` 再匹配 `sdr0`）。
fn friendly_key(type_name: &str, cpu_seen: &mut u32) -> Option<String> {
    let name = type_name.to_ascii_lowercase();
    if name.starts_with("cpuss") {
        let key = format!("cpu_{}", *cpu_seen);
        *cpu_seen += 1;
        return Some(key);
    }
    let fixed = [
        ("mdmq6", "modem"),
        ("mdmss-0", "modem_ss0"),
        ("mdmss-1", "modem_ss1"),
        ("mdmss-2", "modem_ss2"),
        ("sdr0_pa", "pa"),
        ("sdr0", "sdr"),
        ("ethphy", "eth_phy"),
        ("pmx75", "pmic"),
        ("xo_therm", "xo_therm"),
    ];
    for (pattern, key) in fixed {
        if name.starts_with(pattern) {
            return Some(key.to_string());
        }
    }
    if name.starts_with("batt") || name.starts_with("bcl") {
        return Some("battery".to_string());
    }
    if name.starts_with("usb") {
        return Some("usb".to_string());
    }
    None
}

/// GET /api/device/thermal/all — 全部可读 thermal zone（编号表优先，硬件名兜底）。
pub fn device_thermal_all(_state: &AppState) -> (u16, Value) {
    let sensors = read_thermal_zones(std::path::Path::new("/sys/class/thermal")).unwrap_or_default();
    let mut by_zone: HashMap<u32, &Value> = HashMap::new();
    for sensor in &sensors {
        if let Some(zone) = sensor["id"]
            .as_str()
            .and_then(|id| id.strip_prefix("thermal_zone"))
            .and_then(|n| n.parse::<u32>().ok())
        {
            by_zone.insert(zone, sensor);
        }
    }

    let mut data = Map::new();
    let mut resolved: Vec<&str> = Vec::new();
    for (key, zone_number) in KNOWN_ZONES {
        if let Some(zone) = by_zone.get(zone_number) {
            if let Some(temp) = zone["temperature_c"].as_f64() {
                data.insert(key.to_string(), json!(temp));
                resolved.push(key);
            }
        }
    }

    let mut cpu_seen = 0u32;
    for sensor in &sensors {
        let Some(temp) = sensor["temperature_c"].as_f64() else {
            continue;
        };
        let Some(name) = sensor["name"].as_str() else {
            continue;
        };
        let Some(key) = friendly_key(name, &mut cpu_seen) else {
            continue;
        };
        if resolved.contains(&key.as_str()) || data.contains_key(&key) {
            continue;
        }
        data.insert(key, json!(temp));
    }

    let list: Vec<Value> = sensors
        .iter()
        .map(|sensor| {
            json!({
                "id": sensor["id"],
                "zone": sensor["id"].as_str()
                    .and_then(|id| id.strip_prefix("thermal_zone"))
                    .and_then(|n| n.parse::<u32>().ok()),
                "name": sensor["name"],
                "temperature_c": sensor["temperature_c"],
            })
        })
        .collect();
    data.insert("available".to_string(), json!(!data.is_empty()));
    data.insert("sensors".to_string(), json!(list));
    (200, json!({"ok": true, "data": data}))
}

/// GET /api/device/battery/detail — sysfs 扩展电池信息。
pub fn device_battery_detail(_state: &AppState) -> (u16, Value) {
    let read_sysfs = |name: &str| -> Option<String> {
        fs::read_to_string(format!("/sys/class/power_supply/battery/{name}"))
            .ok()
            .map(|s| s.trim().to_string())
    };
    let read_i64 = |name: &str| -> Option<i64> { read_sysfs(name)?.parse().ok() };

    let capacity = read_i64("capacity");
    let status = read_sysfs("status");
    let voltage_uv = read_i64("voltage_now");
    let voltage_max_uv = read_i64("voltage_max");
    let voltage_ocv_uv = read_i64("voltage_ocv");
    let current_ua = read_i64("current_now");
    // PM7550B 的 power_now 不可靠，用 V * I 计算。
    let _ = read_i64("power_now");
    let temp_tenths = read_i64("temp");
    let charge_type = read_sysfs("charge_type");
    let health = read_sysfs("health");
    let cycle_count = read_i64("cycle_count");
    let charge_counter_uah = read_i64("charge_counter");
    let charge_full_uah = read_i64("charge_full");
    let charge_full_design_uah = read_i64("charge_full_design");
    let time_to_full = read_i64("time_to_full_avg").filter(|value| *value >= 0);
    let time_to_empty = read_i64("time_to_empty_avg").filter(|value| *value >= 0);

    let power_mw = voltage_uv
        .zip(current_ua)
        .map(|(voltage, current)| (voltage as f64 * current as f64 / 1e9) as i64);
    let available = capacity.is_some() || status.is_some() || voltage_uv.is_some();

    (
        200,
        json!({"ok": true, "data": {
            "available": available,
            "capacity": capacity,
            "status": status,
            "voltage_mv": voltage_uv.map(|value| value / 1000),
            "voltage_max_mv": voltage_max_uv.map(|value| value / 1000),
            "voltage_ocv_mv": voltage_ocv_uv.map(|value| value / 1000),
            "current_ma": current_ua.map(|value| value / 1000),
            "power_mw": power_mw,
            "temperature_c": temp_tenths.map(|value| value as f64 / 10.0),
            "charge_type": charge_type,
            "health": health,
            "cycle_count": cycle_count,
            "charge_counter_mah": charge_counter_uah.map(|value| value / 1000),
            "charge_full_mah": charge_full_uah.map(|value| value / 1000),
            "charge_full_design_mah": charge_full_design_uah.map(|value| value / 1000),
            "time_to_full_secs": time_to_full,
            "time_to_empty_secs": time_to_empty,
        }}),
    )
}

pub fn device_reboot(_state: &AppState) -> (u16, Value) {
    match ubus::call("system", "reboot", Some("{}")) {
        Ok(data) => (200, json!({"ok": true, "data": data})),
        Err(e) => (503, json!({"ok": false, "error": e})),
    }
}

/// POST /api/device/shutdown — 通过固件关机。
pub fn device_shutdown(_state: &AppState) -> (u16, Value) {
    match ubus::call(
        "zwrt_mc.device.manager",
        "device_poweroff",
        Some(r#"{"moduleName":"zte-agent"}"#),
    ) {
        Ok(data) => (200, json!({"ok": true, "data": data})),
        Err(e) => (503, json!({"ok": false, "error": e})),
    }
}

/// POST /api/system/restart-agent — 1 秒后杀掉自己，由 supervisor 拉起。
pub fn agent_restart(_state: &AppState) -> (u16, Value) {
    let script = "sleep 1; kill $(pidof zte-agent) 2>/dev/null; sleep 1; sh /data/local/tmp/start_zte_agent.sh >/dev/null 2>&1 &";
    match std::process::Command::new("sh")
        .args(["-c", script])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(_) => (200, json!({"ok": true, "message": "agent 将在约 2 秒后重启"})),
        Err(e) => (
            500,
            json!({"ok": false, "error": format!("启动重启进程失败: {e}")}),
        ),
    }
}

// factory_reset is ZTE-specific (zwrt_bsp.power) — may require re-enabling that daemon
pub fn device_factory_reset(_state: &AppState) -> (u16, Value) {
    match ubus::call("zwrt_bsp.power", "factory_reset", Some("{}")) {
        Ok(data) => (200, json!({"ok": true, "data": data})),
        Err(e) => (503, json!({"ok": false, "error": e})),
    }
}

pub fn charge_control_get(state: &AppState) -> (u16, Value) {
    let read_sysfs = |path: &str| -> String {
        fs::read_to_string(path)
            .unwrap_or_default()
            .trim()
            .to_string()
    };

    let battery_status = read_sysfs("/sys/class/power_supply/battery/status");
    let capacity: i64 = read_sysfs("/sys/class/power_supply/battery/capacity")
        .parse()
        .unwrap_or(0);

    let charging_stopped = state
        .cache
        .charger_list(cache::CHARGER_TTL)
        .ok()
        .and_then(|v| {
            v["direct_power_supply_mode"]
                .as_str()
                .map(|s| s == "enable")
        })
        .unwrap_or(false);

    let (limit_enabled, limit_pct, hysteresis, manual_override) = state.charge_limit.get();

    (
        200,
        json!({
            "ok": true,
            "data": {
                "charging_stopped": charging_stopped,
                "battery_status": battery_status,
                "capacity": capacity,
                "charge_limit_enabled": limit_enabled,
                "charge_limit": limit_pct,
                "hysteresis": hysteresis,
                "manual_override": manual_override,
            }
        }),
    )
}

pub fn charge_control_set(state: &AppState, body: &[u8]) -> (u16, Value) {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) => return (400, json!({"ok": false, "error": "无效的 JSON"})),
    };

    // Manual charge stop/resume via ubus (inverted: "enable" = stop, "disable" = start)
    if let Some(stopped) = parsed["charging_stopped"].as_bool() {
        let mode = if stopped { "enable" } else { "disable" };
        let params = format!(r#"{{"direct_power_supply_mode":"{mode}"}}"#);
        let result = ubus::call("zwrt_bsp.charger", "set", Some(&params));
        // The trailing charge_control_get must reflect this write, not the cache.
        state.cache.invalidate(cache::CHARGER);
        if let Err(e) = result {
            return (
                500,
                json!({"ok": false, "error": format!("充电器 ubus：{e}")}),
            );
        }
        // Set manual override so enforcer doesn't fight the user
        state.charge_limit.set_manual_override(stopped);
    }

    // Charge limit settings
    if parsed.get("charge_limit_enabled").is_some()
        || parsed.get("charge_limit").is_some()
        || parsed.get("hysteresis").is_some()
    {
        let (cur_enabled, cur_limit, cur_hysteresis, _) = state.charge_limit.get();
        let enabled = parsed["charge_limit_enabled"].as_bool().unwrap_or(cur_enabled);
        let limit = parsed["charge_limit"]
            .as_u64()
            .map(|v| v as u8)
            .unwrap_or(cur_limit);
        let hysteresis = parsed["hysteresis"]
            .as_u64()
            .map(|v| v as u8)
            .unwrap_or(cur_hysteresis);

        if let Err(e) = state.charge_limit.set(enabled, limit, hysteresis) {
            return (400, json!({"ok": false, "error": e}));
        }
        // `set` stops or resumes charging through its own ubus call, so the
        // trailing charge_control_get must not answer from the cache.
        state.cache.invalidate(cache::CHARGER);
    }

    // Return updated state
    charge_control_get(state)
}

pub fn device_power_save_get(_state: &AppState, body: &[u8]) -> (u16, Value) {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) => return (400, json!({"ok": false, "error": "无效的 JSON"})),
    };
    match ubus::call(
        "zwrt_mc.device.manager",
        "get_device_info",
        Some(&parsed.to_string()),
    ) {
        Ok(data) => (200, json!({"ok": true, "data": data})),
        Err(e) => (503, json!({"ok": false, "error": e})),
    }
}

pub fn device_power_save_set(_state: &AppState, body: &[u8]) -> (u16, Value) {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) => return (400, json!({"ok": false, "error": "无效的 JSON"})),
    };
    match ubus::call(
        "zwrt_mc.device.manager",
        "set_device_info",
        Some(&parsed.to_string()),
    ) {
        Ok(data) => (200, json!({"ok": true, "data": data})),
        Err(e) => (503, json!({"ok": false, "error": e})),
    }
}

pub fn device_fast_boot_get(_state: &AppState) -> (u16, Value) {
    let params = r#"{"deviceInfoList":["quicken_power_on"]}"#;
    match ubus::call("zwrt_mc.device.manager", "get_device_info", Some(params)) {
        Ok(data) => {
            let val = data["quicken_power_on"].as_str().unwrap_or("0");
            (200, json!({"ok": true, "data": {"fast_boot": val}}))
        }
        Err(e) => (503, json!({"ok": false, "error": e})),
    }
}

pub fn device_fast_boot_set(_state: &AppState, body: &[u8]) -> (u16, Value) {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) => return (400, json!({"ok": false, "error": "无效的 JSON"})),
    };
    let val = match parsed["fast_boot"].as_str() {
        Some(v @ ("0" | "1")) => v,
        _ => return (400, json!({"ok": false, "error": "fast_boot 必须为“0”或“1”"})),
    };
    let params = format!(r#"{{"deviceInfoList":{{"quicken_power_on":"{val}"}}}}"#);
    match ubus::call("zwrt_mc.device.manager", "set_device_info", Some(&params)) {
        Ok(_) => (200, json!({"ok": true, "data": {"fast_boot": val}})),
        Err(e) => (503, json!({"ok": false, "error": e})),
    }
}

pub fn device_auto_sleep_get(_state: &AppState) -> (u16, Value) {
    let timeout = ubus::uci_get("zwrt_sleep.ztmp_time.SysIdTime").unwrap_or_default();
    let switch = ubus::uci_get("zwrt_sleep.ztmp_switch.sleepSwitch").unwrap_or_default();
    let status = ubus::uci_get("zwrt_sleep.ztmp_status.sleepStatus").unwrap_or_default();
    (
        200,
        json!({
            "ok": true,
            "data": {
                "enabled": switch == "1",
                "timeout": timeout,
                "status": status,
            }
        }),
    )
}

pub fn device_auto_sleep_set(_state: &AppState, body: &[u8]) -> (u16, Value) {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(_) => return (400, json!({"ok": false, "error": "无效的 JSON"})),
    };

    if let Some(enabled) = parsed["enabled"].as_bool() {
        let params = format!(r#"{{"switch":{}}}"#, enabled);
        if let Err(e) = ubus::call("zwrt_zte_sleep_faw.wakelock", "enableAutoSleep", Some(&params))
        {
            return (503, json!({"ok": false, "error": format!("enableAutoSleep 失败：{e}")}));
        }
        // Persist to UCI so it survives reboots
        let val = if enabled { "1" } else { "0" };
        let _ = ubus::uci_set("zwrt_sleep.ztmp_switch.sleepSwitch", val);
    }

    if let Some(timeout) = parsed["timeout"].as_str() {
        let valid = timeout == "-1"
            || timeout
                .parse::<u32>()
                .map(|v| (1..=1440).contains(&v))
                .unwrap_or(false);
        if !valid {
            return (
                400,
                json!({"ok": false, "error": "timeout 必须为 -1 或 1–1440（分钟）"}),
            );
        }
        let params = format!(r#"{{"ufiSleepTime":"{timeout}"}}"#);
        if let Err(e) = ubus::call("zwrt_zte_sleep_faw.wakelock", "set_ufi_sleep", Some(&params)) {
            return (503, json!({"ok": false, "error": format!("set_ufi_sleep 失败：{e}")}));
        }
    }

    device_auto_sleep_get(_state)
}

#[cfg(test)]
mod system_info_tests {
    use super::*;

    const UPTIME: &str = "203076.12 812345.67\n";
    const LOADAVG: &str = "0.52 0.58 0.59 1/160 12345\n";
    const MEMINFO: &str = "\
MemTotal:         463244 kB
MemFree:           91664 kB
MemAvailable:     266476 kB
Buffers:           11740 kB
Cached:           164512 kB
SwapCached:            0 kB
Active:            95988 kB
Shmem:              4172 kB
SwapTotal:             0 kB
SwapFree:              0 kB
";

    #[test]
    fn matches_procd_shape_and_units() {
        let info = system_info_from_proc(UPTIME, LOADAVG, MEMINFO, 1_760_000_000).unwrap();
        assert_eq!(
            info,
            json!({
                "localtime": 1_760_000_000u64,
                "uptime": 203077u64,
                "load": [34079u64, 38011u64, 38666u64],
                "memory": {
                    "total": 474_361_856u64,
                    "free": 93_863_936u64,
                    "shared": 4_272_128u64,
                    "buffered": 12_021_760u64,
                    "available": 272_871_424u64,
                    "cached": 168_460_288u64,
                },
                "swap": {"total": 0u64, "free": 0u64},
            })
        );
    }

    #[test]
    fn whole_second_uptime_is_not_rounded_up() {
        let info = system_info_from_proc("42.00 80.00\n", LOADAVG, MEMINFO, 0).unwrap();
        assert_eq!(info["uptime"], 42);
    }

    #[test]
    fn any_missing_field_falls_back() {
        assert!(system_info_from_proc("", LOADAVG, MEMINFO, 0).is_none());
        assert!(system_info_from_proc(UPTIME, "0.52 0.58\n", MEMINFO, 0).is_none());
        let no_available = MEMINFO.replace("MemAvailable", "MemElsewhere");
        assert!(system_info_from_proc(UPTIME, LOADAVG, &no_available, 0).is_none());
    }

    #[test]
    fn local_epoch_is_near_now() {
        let utc = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let local = local_epoch_now();
        // Within +-14 h of UTC (the widest real zone offsets) and monotone with it.
        assert!(
            local.abs_diff(utc) <= 14 * 3600 + 5,
            "local {local} vs utc {utc}"
        );
    }
}

#[cfg(test)]
mod thermal_tests {
    use super::*;

    #[test]
    fn reads_fresh_values_and_marks_disconnected_sensors_unavailable() {
        let base = std::env::temp_dir().join(format!("u60-thermal-{}", std::process::id()));
        fs::create_dir_all(&base).unwrap();
        for (id, name, temp) in [(16, "cpuss-0", "36800"), (3, "mmw1", "-273000"),
            (33, "sys-therm-5", "-40960"), (27, "zeroc", "0"), (39, "battery", "27000")] {
            let zone = base.join(format!("thermal_zone{id}"));
            fs::create_dir_all(&zone).unwrap();
            fs::write(zone.join("type"), name).unwrap();
            fs::write(zone.join("temp"), temp).unwrap();
        }
        let first = read_thermal_zones(&base).unwrap();
        assert_eq!(first.len(), 4);
        assert!(first[0]["temperature_c"].is_null());
        assert_eq!(first[1]["temperature_c"], 36.8);
        assert!(first[2]["temperature_c"].is_null());
        assert_eq!(hottest_temperature(&first), Some(36.8));
        fs::write(base.join("thermal_zone16/temp"), "42100").unwrap();
        let second = read_thermal_zones(&base).unwrap();
        assert_eq!(second[1]["temperature_c"], 42.1);
        assert_eq!(hottest_temperature(&second), Some(42.1));
        fs::remove_dir_all(base).unwrap();
    }
}
