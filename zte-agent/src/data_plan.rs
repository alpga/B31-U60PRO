//! Monthly data allowance, as the device's own console keeps it.
//!
//! The firmware owns the plan: `zwrt_data get_wwandst_monthlimit` reports the
//! allowance (`value`, a byte count as a string), the alert percentage
//! (`ratio`) and the overflow policy, and `get_wwandst_clearday` reports the
//! day the counter starts over. This module reads and writes exactly those
//! fields, so the dashboard and the stock console never disagree and the
//! setting survives without this agent. The byte counter itself is
//! `get_wwandst`.
//!
//! The only local state is the alert ledger in
//! `/data/local/tmp/openu60-data-plan.json`: it remembers which threshold was
//! already announced this cycle so a banner is not repeated every five minutes.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::alerts;
use crate::handlers::AppState;
use crate::storage::atomic_write;
use crate::ubus;
use crate::util::MutexExt;

const LEDGER_FILE: &str = "/data/local/tmp/openu60-data-plan.json";
const CHECK_EVERY: Duration = Duration::from_secs(300);
const MB: u64 = 1024 * 1024;
/// `zwrt_data` selects the cellular counter with this triple; `web` is the
/// source module the stock console itself uses.
const COUNTER: &str = r#"{"source_module":"web","cid":1,"type":4}"#;
/// Upper bound for the allowance: 100 TiB. Anything larger is a typo.
const MAX_QUOTA_BYTES: u64 = 100 * 1024 * 1024 * 1024 * 1024;

/// The plan as the firmware stores it.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Debug)]
pub struct Plan {
    #[serde(default)]
    pub enabled: bool,
    /// Monthly allowance in bytes; 0 = no allowance set.
    #[serde(default)]
    pub quota_bytes: u64,
    /// Percentage of the allowance at which the firmware warns; 0 = never.
    #[serde(default)]
    pub alert_percent: u8,
    /// Day of the month the counter restarts (1-28).
    #[serde(default = "first_day")]
    pub reset_day: u8,
}

fn first_day() -> u8 {
    1
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Ledger {
    #[serde(default)]
    last_month: u64,
    #[serde(default)]
    alerted: Vec<u8>,
    #[serde(default)]
    last_day: u64,
    #[serde(default)]
    day_alerted: bool,
    /// Set only when the ledger actually changes; avoids a 5-minute fsync loop.
    #[serde(skip, default)]
    dirty: bool,
}

pub struct DataPlan {
    ledger: Mutex<Ledger>,
}

fn load_ledger() -> Ledger {
    std::fs::read(LEDGER_FILE)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Saved>(&bytes).ok())
        .map(|saved| saved.ledger)
        .unwrap_or_default()
}

/// The file also held the old locally-stored plan; only the ledger is kept now.
#[derive(Default, Deserialize)]
struct Saved {
    #[serde(default)]
    ledger: Ledger,
}

fn persist(ledger: &Ledger) {
    if let Ok(bytes) = serde_json::to_vec_pretty(&json!({ "ledger": ledger })) {
        let _ = atomic_write(std::path::Path::new(LEDGER_FILE), &bytes);
    }
}

/// A firmware field that may arrive as a number or as a string.
fn number(value: &Value) -> u64 {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|s| s.trim().parse().ok()))
        .unwrap_or(0)
}

fn monthlimit() -> Option<Value> {
    ubus::call("zwrt_data", "get_wwandst_monthlimit", Some(COUNTER)).ok()
}

/// The plan the device currently holds.
pub fn plan() -> Option<Plan> {
    let limit = monthlimit()?;
    let clear = ubus::call("zwrt_data", "get_wwandst_clearday", Some(COUNTER)).ok();
    Some(Plan {
        enabled: number(&limit["enable"]) == 1,
        quota_bytes: number(&limit["value"]),
        alert_percent: number(&limit["ratio"]).min(100) as u8,
        reset_day: clear
            .as_ref()
            .map(|c| number(&c["clearday"]).clamp(1, 28) as u8)
            .unwrap_or_else(first_day),
    })
}

/// (cycle bytes, today bytes) from the firmware's own counter.
fn usage() -> Option<(u64, u64)> {
    let stats = ubus::call("zwrt_data", "get_wwandst", Some(COUNTER)).ok()?;
    let bytes = |prefix: &str| -> u64 {
        number(&stats[format!("{prefix}_rx_bytes")]) + number(&stats[format!("{prefix}_tx_bytes")])
    };
    Some((bytes("month"), bytes("day")))
}

/// (year, month 1-12, day) in the router's local time.
fn today() -> (i32, u32, u32) {
    // SAFETY: plain libc time calls on a zeroed tm.
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        (tm.tm_year + 1900, tm.tm_mon as u32 + 1, tm.tm_mday as u32)
    }
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        _ => 28,
    }
}

/// Days until the counter resets, counting today as day 0 of what is left.
fn days_left(reset_day: u32) -> u32 {
    let (year, month, day) = today();
    if day < reset_day {
        reset_day - day
    } else {
        days_in_month(year, month) - day + reset_day
    }
}

fn human(bytes: u64) -> String {
    let gb = bytes as f64 / (1024.0 * MB as f64);
    if gb >= 1.0 {
        format!("{gb:.2} GB")
    } else {
        format!("{:.0} MB", bytes as f64 / MB as f64)
    }
}

impl DataPlan {
    pub fn new() -> Self {
        Self {
            ledger: Mutex::new(load_ledger()),
        }
    }

    pub fn start(self: &Arc<Self>, _state: Arc<AppState>) {
        let me = Arc::clone(self);
        let _ = crate::system::try_spawn_named("data-plan", move || {
            // Let the modem and the counter settle after boot before judging.
            std::thread::sleep(Duration::from_secs(60));
            loop {
                me.check();
                std::thread::sleep(CHECK_EVERY);
            }
        });
    }

    /// Announces the firmware's own thresholds once per cycle. The plan itself
    /// is not ours to enforce: the firmware warns at `ratio` and acts on
    /// `overflow` on its own.
    fn check(&self) {
        let Some((month, day)) = usage() else { return };
        let Some(plan) = plan() else { return };
        let mut ledger = self.ledger.safe_lock();
        let mut pending: Option<(String, String, Value)> = None;

        // A counter that went down means the firmware started a new cycle (or day).
        if month + MB < ledger.last_month {
            ledger.alerted.clear();
            ledger.dirty = true;
        }
        if day + MB < ledger.last_day {
            ledger.day_alerted = false;
            ledger.dirty = true;
        }
        if ledger.last_month != month {
            ledger.last_month = month;
            ledger.dirty = true;
        }
        if ledger.last_day != day {
            ledger.last_day = day;
            ledger.dirty = true;
        }

        if plan.enabled && plan.quota_bytes > 0 {
            let percent = (month.saturating_mul(100) / plan.quota_bytes).min(999) as u8;
            let mut thresholds: Vec<u8> = Vec::new();
            if plan.alert_percent > 0 {
                thresholds.push(plan.alert_percent);
            }
            thresholds.push(100);
            let crossed = thresholds
                .iter()
                .copied()
                .filter(|p| percent >= *p && !ledger.alerted.contains(p))
                .max();
            if let Some(top) = crossed {
                // One alert for the highest new threshold; lower ones count as sent.
                for threshold in thresholds.iter().copied().filter(|q| *q <= top) {
                    if !ledger.alerted.contains(&threshold) {
                        ledger.alerted.push(threshold);
                        ledger.dirty = true;
                    }
                }
                let quota = human(plan.quota_bytes);
                let used = human(month);
                pending = Some(if top >= 100 {
                    (
                        "data_quota_exhausted".to_string(),
                        "You have used all of your {quota} data plan ({used} used).".to_string(),
                        json!({"quota": quota, "used": used}),
                    )
                } else {
                    (
                        "data_quota".to_string(),
                        "You have used {percent}% of your {quota} data plan ({used} used)."
                            .to_string(),
                        json!({"percent": top, "quota": quota, "used": used}),
                    )
                });
            }
        }

        if ledger.dirty {
            ledger.dirty = false;
            persist(&ledger);
        }
        drop(ledger);

        if let Some((code, body, args)) = pending {
            alerts::push("warn", &code, "Data usage alert", &body, args);
        }
    }

    /// GET /api/data-plan
    pub fn get(&self) -> (u16, Value) {
        let Some(plan) = plan() else {
            return (
                503,
                json!({"ok": false, "error": "the firmware did not report a data plan"}),
            );
        };
        let (month, day) = usage().unwrap_or((0, 0));
        let percent = if plan.quota_bytes > 0 {
            (month as f64 * 100.0 / plan.quota_bytes as f64).min(999.0)
        } else {
            0.0
        };
        (
            200,
            json!({"ok": true, "data": {
                "plan": plan,
                "usage": {
                    "cycle_bytes": month,
                    "today_bytes": day,
                    "quota_bytes": plan.quota_bytes,
                    "percent": percent,
                    "days_left": days_left(plan.reset_day as u32),
                }
            }}),
        )
    }

    /// PUT /api/data-plan — body: {"enabled", "quota_gb"|"quota_bytes", "alert_percent", "reset_day"}
    pub fn set(&self, body: &[u8]) -> (u16, Value) {
        let parsed: Value = match serde_json::from_slice(body) {
            Ok(parsed) => parsed,
            Err(e) => {
                return (
                    400,
                    json!({"ok": false, "error": format!("invalid data plan: {e}")}),
                )
            }
        };
        let current = monthlimit().unwrap_or(Value::Null);
        let stored = plan().unwrap_or_default();

        let quota_bytes = if let Some(gb) = parsed["quota_gb"].as_f64() {
            if !gb.is_finite() || gb < 0.0 {
                return (400, json!({"ok": false, "error": "quota_gb must be zero or more"}));
            }
            (gb * 1024.0 * MB as f64).round() as u64
        } else if parsed.get("quota_bytes").is_some() {
            number(&parsed["quota_bytes"])
        } else {
            stored.quota_bytes
        };
        if quota_bytes > MAX_QUOTA_BYTES {
            return (400, json!({"ok": false, "error": "allowance too large"}));
        }

        let enabled = parsed["enabled"]
            .as_bool()
            .unwrap_or(stored.enabled || quota_bytes > 0);
        let alert_percent = parsed["alert_percent"]
            .as_u64()
            .map(|p| p.min(100) as u8)
            .unwrap_or(stored.alert_percent);
        let reset_day = parsed["reset_day"]
            .as_u64()
            .map(|d| d as u8)
            .unwrap_or(stored.reset_day);
        if !(1..=28).contains(&reset_day) {
            return (400, json!({"ok": false, "error": "reset_day must be 1-28"}));
        }

        // `type` and `overflow` are the firmware's own bookkeeping; echoing them
        // back keeps this write from resetting the stock console's settings.
        let args = json!({
            "source_module": "web",
            "cid": 1,
            "enable": i64::from(enabled),
            "type": current["type"].as_i64().unwrap_or(4),
            "value": quota_bytes.to_string(),
            "ratio": alert_percent,
            "overflow": current["overflow"].as_i64().unwrap_or(0),
        });
        if let Err(e) = ubus::call("zwrt_data", "set_wwandst_monthlimit", Some(&args.to_string())) {
            return (
                502,
                json!({"ok": false, "error": format!("ubus call failed: {e}")}),
            );
        }

        if reset_day != stored.reset_day {
            let args = json!({
                "source_module": "web",
                "cid": 1,
                "type": current["type"].as_i64().unwrap_or(4),
                "enable": 1,
                "clearday": reset_day,
            });
            if let Err(e) =
                ubus::call("zwrt_data", "set_wwandst_clearday", Some(&args.to_string()))
            {
                return (
                    502,
                    json!({"ok": false, "error": format!("ubus call failed: {e}")}),
                );
            }
        }

        // A new allowance means thresholds already passed may alert again.
        {
            let mut ledger = self.ledger.safe_lock();
            if stored.quota_bytes != quota_bytes || stored.alert_percent != alert_percent {
                ledger.alerted.clear();
                ledger.dirty = true;
            }
            if ledger.dirty {
                ledger.dirty = false;
                persist(&ledger);
            }
        }
        self.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_lengths_include_leap_years() {
        assert_eq!(days_in_month(2028, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(2026, 11), 30);
    }

    #[test]
    fn human_sizes_are_readable() {
        assert_eq!(human(1536 * MB), "1.50 GB");
        assert_eq!(human(300 * MB), "300 MB");
    }

    #[test]
    fn firmware_numbers_arrive_as_strings_or_integers() {
        assert_eq!(number(&json!("429496729600")), 429_496_729_600);
        assert_eq!(number(&json!(95)), 95);
        assert_eq!(number(&json!("")), 0);
        assert_eq!(number(&Value::Null), 0);
    }

    #[test]
    fn reset_day_outside_one_to_twenty_eight_is_rejected() {
        let plan = DataPlan::new();
        let (status, _) = plan.set(br#"{"enabled":true,"quota_gb":10,"reset_day":0}"#);
        assert_eq!(status, 400);
        let (status, _) = plan.set(br#"{"enabled":true,"quota_gb":10,"reset_day":31}"#);
        assert_eq!(status, 400);
    }

    #[test]
    fn an_absurd_allowance_is_rejected_before_ubus() {
        let plan = DataPlan::new();
        let (status, _) = plan.set(br#"{"quota_gb":200000000}"#);
        assert_eq!(status, 400);
        let (status, _) = plan.set(br#"{"quota_gb":-1}"#);
        assert_eq!(status, 400);
    }

    #[test]
    fn the_old_local_plan_file_still_yields_its_ledger() {
        let saved: Saved =
            serde_json::from_str(r#"{"plan":{"enabled":true,"quota_mb":1024},"ledger":{"alerted":[80]}}"#)
                .unwrap();
        assert_eq!(saved.ledger.alerted, vec![80]);
    }
}
