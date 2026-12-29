//! Time zone and network time for what the router shows (touchscreen and web panel).
//!
//! This firmware keeps the system clock on **local time** and leaves `/etc/TZ` at
//! UTC: `date` prints 11:45 in Beijing, `zwrt_sntp get_systime` reports the same
//! 11:45 as `localtime`, and `time_from_utc` in `get_ntp_info` carries the offset
//! the display layer applies. Anything that treats the clock as UTC therefore
//! reads eight hours fast and "corrects" the clock by -8 h — which is exactly what
//! the first version of this module did.
//!
//! So the clock is not touched here at all. Time is set and corrected through the
//! firmware's own NTP client (`zwrt_sntp`), which uses the same servers as the
//! stock console and applies its own offset model. What this module owns is the
//! *zone*: roaming networks often report none or the wrong one.
//!
//! - automatic zone: the offset the router's own network reports (NITZ), else the
//!   zone the client last reported, else UTC;
//! - manual zone: an IANA name from the built-in table (DST rules included) or a
//!   fixed "UTC+08:00" offset;
//! - network time: the firmware's NTP client on demand, or the time typed in by
//!   hand through `zwrt_sntp set_manual_time`.
//!
//! GET/PUT /api/system/time, GET /api/system/timezones.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::storage::atomic_write;
use crate::ubus;
use crate::util::MutexExt;

const FILE: &str = "/data/local/tmp/openu60-time.json";
/// LuCI's zone table, when this firmware ships it.
const TZDATA: &str = "/usr/lib/lua/luci/sys/zoneinfo/tzdata.lua";
const SYNC_EVERY: Duration = Duration::from_secs(6 * 3600);
/// How long a correction is watched for. A server answers within a second or
/// two; this only has to cover the round trip.
const CORRECTION_WAIT: Duration = Duration::from_secs(4);
/// How long the firmware gets before the attempt is reported as unanswered,
/// used only while it has never confirmed an SNTP exchange.
const SYNC_TIMEOUT: Duration = Duration::from_secs(12);

/// IANA name → POSIX TZ rule. Covers the zones this device realistically sees;
/// `tzdata.lua` on the firmware extends it when present.
const BUILTIN_ZONES: &[(&str, &str)] = &[
    ("UTC", "UTC0"),
    ("Asia/Shanghai", "CST-8"),
    ("Asia/Chongqing", "CST-8"),
    ("Asia/Urumqi", "<+06>-6"),
    ("Asia/Hong_Kong", "HKT-8"),
    ("Asia/Macau", "CST-8"),
    ("Asia/Taipei", "CST-8"),
    ("Asia/Tokyo", "JST-9"),
    ("Asia/Seoul", "KST-9"),
    ("Asia/Singapore", "<+08>-8"),
    ("Asia/Kuala_Lumpur", "<+08>-8"),
    ("Asia/Bangkok", "<+07>-7"),
    ("Asia/Jakarta", "WIB-7"),
    ("Asia/Manila", "PST-8"),
    ("Asia/Kolkata", "IST-5:30"),
    ("Asia/Dubai", "<+04>-4"),
    ("Asia/Riyadh", "<+03>-3"),
    ("Europe/London", "GMT0BST,M3.5.0/1,M10.5.0"),
    ("Europe/Dublin", "GMT0IST,M3.5.0/1,M10.5.0"),
    ("Europe/Paris", "CET-1CEST,M3.5.0,M10.5.0/3"),
    ("Europe/Berlin", "CET-1CEST,M3.5.0,M10.5.0/3"),
    ("Europe/Madrid", "CET-1CEST,M3.5.0,M10.5.0/3"),
    ("Europe/Rome", "CET-1CEST,M3.5.0,M10.5.0/3"),
    ("Europe/Amsterdam", "CET-1CEST,M3.5.0,M10.5.0/3"),
    ("Europe/Moscow", "MSK-3"),
    ("Europe/Istanbul", "<+03>-3"),
    ("America/New_York", "EST5EDT,M3.2.0,M11.1.0"),
    ("America/Chicago", "CST6CDT,M3.2.0,M11.1.0"),
    ("America/Denver", "MST7MDT,M3.2.0,M11.1.0"),
    ("America/Los_Angeles", "PST8PDT,M3.2.0,M11.1.0"),
    ("America/Vancouver", "PST8PDT,M3.2.0,M11.1.0"),
    ("America/Sao_Paulo", "<-03>3"),
    ("America/Mexico_City", "CST6"),
    ("Australia/Sydney", "AEST-10AEDT,M10.1.0,M4.1.0/3"),
    ("Australia/Perth", "AWST-8"),
    ("Pacific/Auckland", "NZST-12NZDT,M9.5.0,M4.1.0/3"),
];

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Settings {
    /// "auto" or "manual".
    #[serde(default = "auto")]
    pub tz_mode: String,
    /// Manual zone: IANA name ("Asia/Shanghai") or a fixed offset ("UTC+08:00").
    #[serde(default)]
    pub zone: String,
    /// The zone a client last reported, and its offset then (fallback for names
    /// the table does not know).
    #[serde(default)]
    pub phone_zone: String,
    #[serde(default)]
    pub phone_offset_minutes: i32,
    /// Ask the firmware's NTP client every six hours.
    #[serde(default = "yes")]
    pub time_auto: bool,
    #[serde(default)]
    pub last_sync: u64,
    #[serde(default)]
    pub last_sync_server: String,
    #[serde(default)]
    pub last_sync_error: String,
}

fn auto() -> String {
    "auto".into()
}
fn yes() -> bool {
    // Off by default: the firmware already sets the clock from the cellular
    // network (NITZ), and a periodic NTP round is only needed where there is no
    // cellular service at all.
    false
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            tz_mode: auto(),
            zone: String::new(),
            phone_zone: String::new(),
            phone_offset_minutes: 0,
            time_auto: false,
            last_sync: 0,
            last_sync_server: String::new(),
            last_sync_error: String::new(),
        }
    }
}

static SETTINGS: Mutex<Option<Settings>> = Mutex::new(None);

fn with_settings<R>(f: impl FnOnce(&mut Settings) -> R) -> R {
    let mut guard = SETTINGS.safe_lock();
    if guard.is_none() {
        *guard = Some(
            std::fs::read(FILE)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or_default(),
        );
    }
    f(guard.as_mut().expect("initialised above"))
}

fn settings() -> Settings {
    with_settings(|s| s.clone())
}

fn save(settings: &Settings) {
    if let Ok(bytes) = serde_json::to_vec_pretty(settings) {
        let _ = atomic_write(std::path::Path::new(FILE), &bytes);
    }
}

/// The zone table: built-in entries plus whatever `tzdata.lua` adds. Parsed once
/// at first use — `zone_list()` and `zone_offset()` can be called many times per
/// minute, and re-reading + de-duplicating the Lua table on every call was O(n²)
/// file IO.
fn zones() -> &'static [(String, String)] {
    static ZONES: OnceLock<Vec<(String, String)>> = OnceLock::new();
    ZONES.get_or_init(|| {
        let mut table: Vec<(String, String)> = BUILTIN_ZONES
            .iter()
            .map(|(name, rule)| (name.to_string(), rule.to_string()))
            .collect();
        let mut seen: HashSet<String> = table.iter().map(|(name, _)| name.clone()).collect();
        let text = std::fs::read_to_string(TZDATA).unwrap_or_default();
        for line in text.lines() {
            // Format: { 'Asia/Shanghai', 'CST-8' },
            let mut parts = line.split('\'');
            parts.next();
            let Some(name) = parts.next() else { continue };
            parts.next();
            let Some(rule) = parts.next() else { continue };
            let name = name.trim().replace(' ', "_");
            let rule = rule.trim();
            if name.is_empty() || rule.is_empty() {
                continue;
            }
            if seen.insert(name.clone()) {
                table.push((name, rule.to_string()));
            }
        }
        table.sort_by(|a, b| a.0.cmp(&b.0));
        table
    })
}

/// rule → (unix minute, offset): `date` evaluates DST rules; asked at most once
/// a minute per rule.
static OFFSET_CACHE: Mutex<Option<HashMap<String, (u64, i32)>>> = Mutex::new(None);

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// "UTC+08:00" / "UTC-3:30" / "UTC" → minutes.
pub fn parse_fixed(zone: &str) -> Option<i32> {
    let rest = zone
        .strip_prefix("UTC")
        .or_else(|| zone.strip_prefix("GMT"))?;
    if rest.is_empty() {
        return Some(0);
    }
    let (sign, rest) = match rest.as_bytes()[0] {
        b'+' => (1, &rest[1..]),
        b'-' => (-1, &rest[1..]),
        _ => return None,
    };
    let (hours, minutes) = rest.split_once(':').unwrap_or((rest, "0"));
    let (hours, minutes): (i32, i32) = (hours.parse().ok()?, minutes.parse().ok()?);
    (hours <= 14 && minutes < 60).then_some(sign * (hours * 60 + minutes))
}

pub fn format_fixed(minutes: i32) -> String {
    let sign = if minutes < 0 { '-' } else { '+' };
    let abs = minutes.abs();
    format!("UTC{sign}{:02}:{:02}", abs / 60, abs % 60)
}

fn rule_offset(rule: &str) -> Option<i32> {
    let minute = now() / 60;
    {
        let mut cache = OFFSET_CACHE.safe_lock();
        let cache = cache.get_or_insert_with(HashMap::new);
        if let Some((at, offset)) = cache.get(rule) {
            if *at == minute {
                return Some(*offset);
            }
        }
    }
    let output = std::process::Command::new("date")
        .env("TZ", rule)
        .arg("+%z")
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.len() != 5 {
        return None;
    }
    let sign = if text.starts_with('-') { -1 } else { 1 };
    let offset = sign * (text[1..3].parse::<i32>().ok()? * 60 + text[3..5].parse::<i32>().ok()?);
    let mut cache = OFFSET_CACHE.safe_lock();
    cache
        .get_or_insert_with(HashMap::new)
        .insert(rule.to_string(), (minute, offset));
    Some(offset)
}

/// Offset now for an IANA name or fixed offset; `None` if unknown.
pub fn zone_offset(zone: &str) -> Option<i32> {
    if let Some(minutes) = parse_fixed(zone) {
        return Some(minutes);
    }
    let rule = zones().iter().find(|(name, _)| name == zone)?.1.as_str();
    rule_offset(rule)
}

fn known_zone(zone: &str) -> bool {
    parse_fixed(zone).is_some() || zones().iter().any(|(name, _)| name == zone)
}

/// The offset the cellular network reported (NITZ), if the firmware has one.
fn network_offset() -> Option<i32> {
    let config = ubus::uci_show_map(&ubus::uci_show("zte_nwinfo").ok()?);
    let get = |key: &str| config.get(&format!("zte_nwinfo.sys_info.{key}")).cloned();
    if get("nitz_sync_flag").as_deref() != Some("1") {
        return None;
    }
    let hours: f64 = get("nitz_timezone")?.parse().ok()?;
    (hours.abs() <= 14.0).then(|| (hours * 60.0).round() as i32)
}

pub struct Effective {
    pub offset_minutes: i32,
    /// "manual", "network", "phone" or "utc".
    pub source: &'static str,
    pub zone: String,
}

pub fn effective() -> Effective {
    let settings = settings();
    if settings.tz_mode == "manual" {
        if let Some(offset) = zone_offset(&settings.zone) {
            return Effective {
                offset_minutes: offset,
                source: "manual",
                zone: settings.zone,
            };
        }
    }
    if let Some(offset) = network_offset() {
        return Effective {
            offset_minutes: offset,
            source: "network",
            zone: format_fixed(offset),
        };
    }
    if !settings.phone_zone.is_empty() {
        let offset =
            zone_offset(&settings.phone_zone).unwrap_or(settings.phone_offset_minutes);
        return Effective {
            offset_minutes: offset,
            source: "phone",
            zone: settings.phone_zone,
        };
    }
    Effective {
        offset_minutes: 0,
        source: "utc",
        zone: "UTC".into(),
    }
}

/// Split a unix timestamp into (year, month, day, hour, minute, second) using
/// Howard Hinnant's days-to-civil algorithm.
fn civil_parts(timestamp: i64) -> (i64, i64, i64, i64, i64, i64) {
    let days = timestamp.div_euclid(86_400);
    let secs = timestamp.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
    (year, month, day, secs / 3600, secs % 3600 / 60, secs % 60)
}

/// Format a unix timestamp as "YYYY-MM-DD HH:MM:SS" without pulling in a date
/// crate.
fn civil(timestamp: i64) -> String {
    let (year, month, day, hour, minute, second) = civil_parts(timestamp);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}")
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        _ => 28,
    }
}

/// The inverse of [`civil_parts`]: "YYYY-MM-DD HH:MM:SS" → unix seconds.
fn parse_civil(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.len() != 19 {
        return None;
    }
    let field = |from: usize, to: usize| text.get(from..to)?.parse::<i64>().ok();
    let (year, month, day) = (field(0, 4)?, field(5, 7)?, field(8, 10)?);
    let (hour, minute, second) = (field(11, 13)?, field(14, 16)?, field(17, 19)?);
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

/// How far the firmware's idea of the wall clock is from the system clock, in
/// seconds. An NTP correction changes this; it is what makes a sync observable,
/// where two successive readings of the clock itself always differ by a second.
fn skew() -> Option<i64> {
    let local = parse_civil(&system_local()?)?;
    Some(local - now() as i64)
}

/// The local time the firmware reports, "YYYY-MM-DD HH:MM:SS".
fn system_local() -> Option<String> {
    ubus::call("zwrt_sntp", "get_systime", Some("{}"))
        .ok()?
        .get("localtime")?
        .as_str()
        .map(str::to_string)
        .filter(|text| text.len() == 19)
}

/// The firmware's current server and how it sets the clock (NITZ / NTP / manual).
fn ntp_state() -> (String, String) {
    let info = ubus::call("zwrt_sntp", "get_ntp_info", Some("{}")).unwrap_or(Value::Null);
    (
        info["server0"].as_str().unwrap_or("").to_string(),
        info["systime_mode"].as_str().unwrap_or("").to_string(),
    )
}

fn status() -> Value {
    let eff = effective();
    let settings = settings();
    let clock = now();
    let (server, mode) = ntp_state();
    json!({
        // The system clock carries local time on this firmware, so `get_systime`
        // is the authoritative reading and the fallback formats the raw clock the
        // same way. Adding the offset here — as the first version did — showed
        // every time eight hours fast.
        "local": system_local().unwrap_or_else(|| civil(clock as i64)),
        // True UTC: the raw clock less the zone offset it already contains.
        "utc": clock.saturating_sub(eff.offset_minutes.max(0) as u64 * 60),
        "offset_minutes": eff.offset_minutes,
        "offset_label": format_fixed(eff.offset_minutes),
        "source": eff.source,
        "zone": eff.zone,
        "tz_mode": settings.tz_mode,
        "manual_zone": settings.zone,
        "phone_zone": settings.phone_zone,
        "network_offset_minutes": network_offset(),
        "time_auto": settings.time_auto,
        "time_mode": mode,
        "ntp_server": server,
        "last_sync": settings.last_sync,
        "last_sync_age": if settings.last_sync > 0 {
            clock.saturating_sub(settings.last_sync)
        } else {
            0
        },
        "last_sync_server": settings.last_sync_server,
        "last_sync_error": settings.last_sync_error,
    })
}

/// GET /api/system/time
pub fn get() -> (u16, Value) {
    (200, json!({"ok": true, "data": status()}))
}

/// GET /api/system/timezones — evaluate each distinct POSIX TZ rule once instead
/// of forking `date` once per IANA alias (hundreds of zones share a few rules).
pub fn zone_list() -> (u16, Value) {
    let mut by_rule: HashMap<&str, Option<i32>> = HashMap::new();
    let list: Vec<Value> = zones()
        .iter()
        .map(|(name, rule)| {
            let offset = if let Some(minutes) = parse_fixed(name) {
                Some(minutes)
            } else {
                *by_rule
                    .entry(rule.as_str())
                    .or_insert_with(|| rule_offset(rule))
            };
            json!({"name": name, "offset_minutes": offset})
        })
        .collect();
    (200, json!({"ok": true, "data": {"zones": list}}))
}

fn bad(message: &str) -> (u16, Value) {
    (400, json!({"ok": false, "error": message}))
}

/// PUT /api/system/time
pub fn set(body: &[u8]) -> (u16, Value) {
    let Ok(parsed) = serde_json::from_slice::<Value>(body) else {
        return bad("invalid JSON");
    };
    let mut sync_now = parsed["sync_now"].as_bool() == Some(true);

    let rejected = with_settings(|settings| {
        let before = settings.clone();
        if let Some(mode) = parsed["tz_mode"].as_str() {
            if mode != "auto" && mode != "manual" {
                return Some(bad("tz_mode must be auto or manual"));
            }
            settings.tz_mode = mode.to_string();
        }
        if let Some(zone) = parsed["zone"].as_str() {
            let zone = zone.trim().replace(' ', "_");
            if !known_zone(&zone) {
                return Some(bad("unknown time zone"));
            }
            settings.zone = zone;
        }
        if settings.tz_mode == "manual" && settings.zone.is_empty() {
            return Some(bad("choose a zone for manual mode"));
        }
        if let Some(zone) = parsed["phone_zone"].as_str() {
            settings.phone_zone = zone.trim().replace(' ', "_");
            if let Some(offset) = parsed["phone_offset_minutes"].as_i64() {
                settings.phone_offset_minutes = offset.clamp(-14 * 60, 14 * 60) as i32;
            }
        }
        if let Some(on) = parsed["time_auto"].as_bool() {
            if on && !settings.time_auto {
                sync_now = true;
            }
            settings.time_auto = on;
        }
        if let Some(target) = wanted_time(&parsed) {
            // A typed-in time only makes sense without network time.
            match target {
                Ok(args) => {
                    if let Err(e) = set_manual_time(&args) {
                        return Some((502, json!({"ok": false, "error": e})));
                    }
                    settings.time_auto = false;
                    settings.last_sync_error.clear();
                }
                Err(e) => return Some(bad(&e)),
            }
        }
        if *settings != before {
            save(settings);
        }
        None
    });
    if let Some(response) = rejected {
        return response;
    }
    if sync_now {
        sync();
    }
    get()
}

/// A wall-clock time the user typed, as `zwrt_sntp set_manual_time` wants it.
fn validate_parts(parts: (i64, i64, i64, i64, i64, i64)) -> Result<Value, String> {
    let (year, month, day, hour, minute, second) = parts;
    if !(2000..=2100).contains(&year) {
        return Err("year out of range".into());
    }
    if !(1..=12).contains(&month) {
        return Err("month must be 1-12".into());
    }
    if day < 1 || day > days_in_month(year, month) {
        return Err("day out of range for that month".into());
    }
    if !(0..24).contains(&hour) || !(0..60).contains(&minute) || !(0..60).contains(&second) {
        return Err("time out of range".into());
    }
    Ok(json!({
        "year": year, "month": month, "day": day,
        "hour": hour, "minute": minute, "second": second,
    }))
}

/// The time the caller wants, read from `set_local` (wall-clock fields) or, for
/// older clients, `set_utc` (a unix timestamp, shifted by the zone offset
/// because the firmware stores local time).
fn wanted_time(body: &Value) -> Option<Result<Value, String>> {
    if let Some(local) = body.get("set_local") {
        let field = |name: &str| local.get(name).and_then(Value::as_i64);
        let (Some(year), Some(month), Some(day), Some(hour), Some(minute)) =
            (field("year"), field("month"), field("day"), field("hour"), field("minute"))
        else {
            return Some(Err(
                "set_local needs year, month, day, hour and minute".into()
            ));
        };
        let second = field("second").unwrap_or(0);
        return Some(validate_parts((year, month, day, hour, minute, second)));
    }
    let epoch = body.get("set_utc").and_then(Value::as_u64)?;
    if epoch < 1_700_000_000 {
        return Some(Err("time out of range".into()));
    }
    let offset = effective().offset_minutes as i64;
    Some(validate_parts(civil_parts(epoch as i64 + offset * 60)))
}

/// Sets the clock through the firmware, which owns the offset model.
fn set_manual_time(args: &Value) -> Result<(), String> {
    ubus::call("zwrt_sntp", "set_manual_time", Some(&args.to_string())).map(|_| ())
}

fn remember(settings: &mut Settings, server: &str, error: &str) {
    settings.last_sync_server = server.to_string();
    settings.last_sync_error = error.to_string();
    if error.is_empty() {
        settings.last_sync = now();
    }
    save(settings);
}

/// Asks the firmware's own NTP client to sync, then waits for the clock to move.
///
/// Nothing here computes an offset or writes the clock: the firmware applies its
/// own server list and its own local-time model, which is the same thing the
/// stock console does when it syncs.
pub fn sync() {
    let before = skew();
    let mode_before = ntp_state().1;
    if let Err(e) = ubus::call("zwrt_sntp", "ntpclient_sync_rslt", Some(r#"{"sync":true}"#)) {
        eprintln!("[clock] the firmware refused the NTP request: {e}");
        with_settings(|settings| remember(settings, "", &format!("zwrt_sntp: {e}")));
        return;
    }

    let started = std::time::Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(500));
        let (server, mode) = ntp_state();
        // A correction shows up as a change in the skew between the two clocks;
        // two readings of the clock itself always differ by a second.
        let moved = match (before, skew()) {
            (Some(before), Some(after)) => (after - before).abs() > 2,
            _ => false,
        };
        if moved {
            eprintln!("[clock] the firmware corrected the clock from {server}");
            with_settings(|settings| remember(settings, &server, ""));
            return;
        }
        // The firmware only records SNTP as the source once an exchange worked,
        // so a mode change is proof it did — even when the clock needed no change.
        if mode == "SNTP" && mode_before != "SNTP" {
            eprintln!("[clock] the firmware answered {server}; the clock already matched");
            with_settings(|settings| remember(settings, &server, ""));
            return;
        }
        let elapsed = started.elapsed();
        // The firmware has confirmed SNTP before, and nothing moved: the clock
        // was already right. No reason to keep the caller waiting.
        if elapsed >= CORRECTION_WAIT && mode == "SNTP" {
            with_settings(|settings| remember(settings, &server, ""));
            return;
        }
        if elapsed >= SYNC_TIMEOUT {
            break;
        }
    }

    let server = ntp_state().0;
    let error = format!(
        "the device did not finish the NTP exchange within {} s (server {})",
        SYNC_TIMEOUT.as_secs(),
        if server.is_empty() { "unknown" } else { &server }
    );
    eprintln!("[clock] {error}");
    with_settings(|settings| remember(settings, "", &error));
}

pub fn start() {
    let _ = crate::system::try_spawn_named("clock-sync", || {
        // Let the uplink come up after boot first.
        std::thread::sleep(Duration::from_secs(90));
        loop {
            if settings().time_auto {
                sync();
            }
            std::thread::sleep(SYNC_EVERY);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_offsets_round_trip() {
        assert_eq!(parse_fixed("UTC+08:00"), Some(480));
        assert_eq!(parse_fixed("UTC-03:30"), Some(-210));
        assert_eq!(parse_fixed("UTC"), Some(0));
        assert_eq!(parse_fixed("UTC+5"), Some(300));
        assert_eq!(parse_fixed("UTC+15:00"), None);
        assert_eq!(parse_fixed("Asia/Shanghai"), None);
        assert_eq!(format_fixed(-210), "UTC-03:30");
        assert_eq!(format_fixed(345), "UTC+05:45");
    }

    #[test]
    fn civil_formats_dates() {
        assert_eq!(civil(0), "1970-01-01 00:00:00");
        assert_eq!(civil(1_794_394_959), "2026-11-11 11:02:39");
    }

    #[test]
    fn civil_parts_agrees_with_the_formatter() {
        assert_eq!(civil_parts(1_794_394_959), (2026, 11, 11, 11, 2, 39));
        assert_eq!(civil_parts(0), (1970, 1, 1, 0, 0, 0));
    }

    #[test]
    fn parse_civil_is_the_inverse_of_civil() {
        for epoch in [0i64, 1_794_394_959, 1_795_607_957, 2_147_483_647] {
            assert_eq!(parse_civil(&civil(epoch)), Some(epoch), "epoch {epoch}");
        }
        assert_eq!(parse_civil("2026-11-25 11:59:17"), Some(1_795_607_957));
        assert_eq!(parse_civil("not a time"), None);
        assert_eq!(parse_civil("2026-11-25"), None);
    }

    #[test]
    fn a_typed_time_is_validated_before_it_reaches_the_firmware() {
        assert!(validate_parts((2026, 11, 25, 11, 30, 0)).is_ok());
        assert!(validate_parts((2026, 2, 29, 11, 30, 0)).is_err());
        assert!(validate_parts((2028, 2, 29, 11, 30, 0)).is_ok());
        assert!(validate_parts((2026, 13, 1, 0, 0, 0)).is_err());
        assert!(validate_parts((2026, 1, 1, 24, 0, 0)).is_err());
        assert!(validate_parts((1990, 1, 1, 0, 0, 0)).is_err());
    }

    #[test]
    fn the_wall_clock_fields_are_read_without_a_timezone_round_trip() {
        let body = json!({"set_local": {"year": 2026, "month": 11, "day": 25, "hour": 11, "minute": 30}});
        let args = wanted_time(&body).expect("present").expect("valid");
        assert_eq!(args["hour"], 11);
        assert_eq!(args["second"], 0);
        // A legacy unix timestamp is shifted into the zone the router reports.
        let legacy = json!({"set_utc": 1_795_600_000u64});
        assert!(wanted_time(&legacy).expect("present").is_ok());
        assert!(wanted_time(&json!({})).is_none());
        assert!(wanted_time(&json!({"set_local": {"year": 2026}}))
            .expect("present")
            .is_err());
    }

    #[test]
    fn builtin_zone_table_is_usable() {
        assert!(BUILTIN_ZONES.iter().any(|(name, _)| *name == "Asia/Shanghai"));
        assert!(BUILTIN_ZONES.iter().all(|(_, rule)| !rule.is_empty()));
    }
}
