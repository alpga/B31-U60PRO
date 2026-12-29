//! Bounded notification queue for things the owner should know about the router.
//!
//! OpenUI has no push channel, so status notifications (low battery, no service,
//! data quota crossed, hot battery, uplink lost) are recorded here and read back
//! by the dashboard. Each entry carries a stable `code` plus `{placeholders}` in
//! the body, so the web app translates it with its own dictionaries instead of
//! receiving prose in one language.
//!
//! The file is capped at [`MAX_ITEMS`]: a device that runs for months must not
//! grow a log nobody reads. Entries are newest-first on read and acknowledged
//! individually or all at once.

use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::storage::atomic_write;
use crate::util::MutexExt;

const ALERTS_FILE: &str = "/data/local/tmp/openu60-alerts.json";
const MAX_ITEMS: usize = 50;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Alert {
    pub id: u64,
    /// Unix seconds when the condition was recorded.
    pub at: u64,
    /// `info` | `warn` | `error` — drives the banner colour.
    pub level: String,
    /// Stable identifier (`battery_low`, `data_quota`, `no_service`, …). The web
    /// app keys its translations off this, never off the body text.
    pub code: String,
    pub title: String,
    pub body: String,
    /// Substitutions for `{name}` placeholders in `title` and `body`.
    #[serde(default)]
    pub args: Value,
    #[serde(default)]
    pub acked: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct Store {
    #[serde(default)]
    seq: u64,
    #[serde(default)]
    items: Vec<Alert>,
    /// Set only by mutating operations; reads never touch the data partition.
    #[serde(skip, default)]
    dirty: bool,
}

static STORE: Mutex<Option<Store>> = Mutex::new(None);

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn load_store() -> Store {
    std::fs::read(ALERTS_FILE)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Store>(&bytes).ok())
        .unwrap_or_default()
}

fn with_store<R>(f: impl FnOnce(&mut Store) -> R) -> R {
    let mut guard = STORE.safe_lock();
    let store = guard.get_or_insert_with(load_store);
    let result = f(store);
    if store.dirty {
        store.dirty = false;
        if let Ok(bytes) = serde_json::to_vec(&*store) {
            let _ = atomic_write(std::path::Path::new(ALERTS_FILE), &bytes);
        }
    }
    result
}

fn read_store<R>(f: impl FnOnce(&Store) -> R) -> R {
    let mut guard = STORE.safe_lock();
    let store = guard.get_or_insert_with(load_store);
    f(store)
}

/// Record one notification. Repeating the same `code` while the previous entry
/// is still unacknowledged replaces it instead of stacking duplicates: a router
/// that stays hot for an hour should not produce sixty identical banners.
pub fn push(level: &str, code: &str, title: &str, body: &str, args: Value) {
    with_store(|store| {
        let replace_at = store
            .items
            .iter()
            .position(|item| item.code == code && !item.acked);
        store.seq += 1;
        let entry = Alert {
            id: store.seq,
            at: now_secs(),
            level: level.to_string(),
            code: code.to_string(),
            title: title.to_string(),
            body: body.to_string(),
            args,
            acked: false,
        };
        match replace_at {
            Some(index) => store.items[index] = entry,
            None => store.items.push(entry),
        }
        // Keep the newest MAX_ITEMS, dropping acknowledged entries first so an
        // unread warning is never evicted by a stream of routine notices.
        if store.items.len() > MAX_ITEMS {
            let excess = store.items.len() - MAX_ITEMS;
            let mut removed = 0;
            store.items.retain(|item| {
                if removed < excess && item.acked {
                    removed += 1;
                    false
                } else {
                    true
                }
            });
            if store.items.len() > MAX_ITEMS {
                let drop = store.items.len() - MAX_ITEMS;
                store.items.drain(0..drop);
            }
        }
        store.dirty = true;
    });
}

/// Record a condition clearing: acknowledge any unread entry with this code.
pub fn clear(code: &str) {
    with_store(|store| {
        for item in store.items.iter_mut() {
            if item.code == code && !item.acked {
                item.acked = true;
                store.dirty = true;
            }
        }
    });
}

/// GET /api/alerts — newest first. `?unacked=1` returns only unread entries.
pub fn list(unacked_only: bool) -> (u16, Value) {
    let (items, unacked) = read_store(|store| {
        let unacked = store.items.iter().filter(|item| !item.acked).count();
        let mut items: Vec<Alert> = store
            .items
            .iter()
            .filter(|item| !unacked_only || !item.acked)
            .cloned()
            .collect();
        items.reverse();
        (items, unacked)
    });
    (
        200,
        json!({"ok": true, "data": {"items": items, "unacked": unacked}}),
    )
}

/// POST /api/alerts/ack — body: {"ids": [1,2]} or {} to acknowledge everything.
pub fn ack(body: &[u8]) -> (u16, Value) {
    let parsed: Value = if body.is_empty() {
        json!({})
    } else {
        match serde_json::from_slice(body) {
            Ok(value) => value,
            Err(e) => {
                return (
                    400,
                    json!({"ok": false, "error": format!("invalid JSON: {e}")}),
                )
            }
        }
    };
    let ids: Option<Vec<u64>> = parsed["ids"]
        .as_array()
        .map(|list| list.iter().filter_map(Value::as_u64).collect());

    let remaining = with_store(|store| {
        for item in store.items.iter_mut() {
            let hit = match &ids {
                Some(list) => list.contains(&item.id),
                None => true,
            };
            if hit && !item.acked {
                item.acked = true;
                store.dirty = true;
            }
        }
        store.items.iter().filter(|item| !item.acked).count()
    });
    (200, json!({"ok": true, "data": {"unacked": remaining}}))
}

/// DELETE /api/alerts — drop acknowledged entries.
pub fn clear_acked() -> (u16, Value) {
    let kept = with_store(|store| {
        let before = store.items.len();
        store.items.retain(|item| !item.acked);
        store.dirty = store.items.len() != before;
        store.items.len()
    });
    (200, json!({"ok": true, "data": {"kept": kept}}))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The queue is process-global; these tests run against it in order and
    /// clear it first so they do not depend on each other.
    fn reset() {
        with_store(|store| {
            store.items.clear();
            store.seq = 0;
        });
    }

    #[test]
    fn repeated_code_replaces_instead_of_stacking() {
        reset();
        push("warn", "battery_low", "Low", "at {n}%", json!({"n": 15}));
        push("warn", "battery_low", "Low", "at {n}%", json!({"n": 14}));
        let (_, value) = list(false);
        let items = value["data"]["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["args"]["n"], 14);
    }

    #[test]
    fn acknowledged_entry_is_not_replaced_by_a_new_one() {
        reset();
        push("warn", "no_service", "No service", "", Value::Null);
        let (_, value) = list(false);
        let id = value["data"]["items"][0]["id"].as_u64().unwrap();
        ack(format!(r#"{{"ids":[{id}]}}"#).as_bytes());
        push("warn", "no_service", "No service", "", Value::Null);
        let (_, value) = list(false);
        assert_eq!(value["data"]["items"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn clear_marks_the_code_read() {
        reset();
        push("error", "hot", "Hot", "", Value::Null);
        clear("hot");
        let (_, value) = list(true);
        assert_eq!(value["data"]["unacked"], 0);
    }

    #[test]
    fn queue_is_capped() {
        reset();
        for i in 0..(MAX_ITEMS + 10) {
            push("info", &format!("code-{i}"), "t", "b", Value::Null);
        }
        let (_, value) = list(false);
        assert_eq!(value["data"]["items"].as_array().unwrap().len(), MAX_ITEMS);
    }

    #[test]
    fn ack_without_ids_acknowledges_everything() {
        reset();
        push("info", "a", "t", "b", Value::Null);
        push("info", "b", "t", "b", Value::Null);
        ack(b"{}");
        let (_, value) = list(true);
        assert_eq!(value["data"]["unacked"], 0);
    }
}
