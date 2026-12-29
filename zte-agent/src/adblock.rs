//! Network-wide ad blocking through the router's own dnsmasq.
//!
//! A block list (anti-AD's dnsmasq list by default, refreshed daily) is
//! sanitised and written to `/tmp/dnsmasq.d`, so every device on the hotspot
//! gets "no such domain" for ad and tracker hosts. dnsmasq logs queries to a
//! tmpfs file that is read and emptied every few seconds for the statistics
//! (queries, blocked, devices, top blocked domains, per hour for 24 h).
//! Pausing removes the list until a deadline; everything is restored after a
//! reboot because the drop-ins live in /tmp.
//!
//! The download goes through the device's own `curl`, like the Clash
//! subscription path: this agent carries no TLS stack of its own.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::process::BoundedCommand;
use crate::util::MutexExt;

const DIR: &str = "/data/local/tmp/openu60-adblock";
const CONF_DNSMASQ: &str = "/tmp/dnsmasq.d/openu60-adblock.conf";
const CONF_LOG: &str = "/tmp/dnsmasq.d/openu60-dnslog.conf";
const LOG_FILE: &str = "/tmp/openu60-dns.log";
const CURL: &str = "/usr/bin/curl";
const DEFAULT_SOURCES: [&str; 2] = [
    "https://anti-ad.net/anti-ad-for-dnsmasq.conf",
    "https://raw.githubusercontent.com/privacy-protection-tools/anti-AD/master/anti-ad-for-dnsmasq.conf",
];
const REFRESH_SECS: u64 = 24 * 3600;
/// anti-AD is about 2 MiB; 16 MiB leaves room for a larger list without letting
/// a wrong URL fill the data partition.
const MAX_LIST_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
struct Config {
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    paused_until: u64,
    #[serde(default)]
    allow: Vec<String>,
    #[serde(default)]
    sources: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            paused_until: 0,
            allow: Vec::new(),
            sources: Vec::new(),
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct ListMeta {
    domains: usize,
    updated_at: u64,
    source: String,
}

#[derive(Default, Clone)]
struct Hour {
    start: u64,
    queries: u64,
    blocked: u64,
    clients: HashSet<String>,
    top: HashMap<String, u64>,
}

pub struct AdBlock {
    config: Mutex<Config>,
    meta: Mutex<ListMeta>,
    hours: Mutex<Vec<Hour>>,
    last_error: Mutex<Option<String>>,
    updating: Mutex<bool>,
    /// The router's own LAN address: its lookups are not a client's.
    router_ip: String,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn valid_domain(domain: &str) -> bool {
    !domain.is_empty()
        && domain.len() < 254
        && domain.contains('.')
        && domain
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.' || b == b'_')
}

fn restart_dnsmasq() {
    let _ = std::process::Command::new("/etc/init.d/dnsmasq")
        .arg("restart")
        .bounded_output();
}

/// Fetch a block list through the device's curl. The URL stays out of argv (it
/// travels on stdin as a curl config), matching the subscription downloader.
fn download(url: &str) -> Result<String, String> {
    if !url.starts_with("https://") {
        return Err("only https sources are accepted".into());
    }
    if !Path::new(CURL).exists() {
        return Err("curl is unavailable on this device".into());
    }
    let mut command = std::process::Command::new(CURL);
    command.args([
        "-sS",
        "-L",
        "--max-redirs",
        "5",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--connect-timeout",
        "10",
        "-m",
        "90",
        "--max-filesize",
        &MAX_LIST_BYTES.to_string(),
        "-K",
        "-",
    ]);
    let config = format!("url = \"{}\"\n", url.replace('\\', "\\\\").replace('"', "\\\""));
    let output = crate::process::output_with_stdin(&mut command, config.as_bytes()).map_err(|e| {
        if e.kind() == std::io::ErrorKind::TimedOut {
            "list download timed out".to_string()
        } else {
            "list download failed or exceeded 16 MiB".to_string()
        }
    })?;
    if output.stdout.len() > MAX_LIST_BYTES {
        return Err("list exceeds 16 MiB".into());
    }
    if !output.status.success() {
        let code = output.status.code().unwrap_or(-1);
        let reason = match code {
            6 => "cannot resolve host",
            7 => "cannot connect",
            28 => "timed out",
            35 | 60 => "TLS handshake or certificate failed",
            47 => "too many redirects",
            63 => "list exceeds 16 MiB",
            _ => "network error",
        };
        return Err(format!("list download failed: {reason} (curl {code})"));
    }
    String::from_utf8(output.stdout).map_err(|_| "list is not valid UTF-8".to_string())
}

impl AdBlock {
    pub fn new() -> Arc<Self> {
        let config: Config = std::fs::read_to_string(format!("{DIR}/config.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let meta: ListMeta = std::fs::read_to_string(format!("{DIR}/list.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Arc::new(Self {
            config: Mutex::new(config),
            meta: Mutex::new(meta),
            hours: Mutex::new(Vec::new()),
            last_error: Mutex::new(None),
            updating: Mutex::new(false),
            router_ip: crate::ubus::uci_get("network.lan.ipaddr")
                .ok()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "192.168.0.1".into()),
        })
    }

    fn save(&self) {
        let _ = std::fs::create_dir_all(DIR);
        let body = serde_json::to_string(&*self.config.safe_lock()).unwrap_or_default();
        let _ = crate::storage::atomic_write(
            Path::new(&format!("{DIR}/config.json")),
            body.as_bytes(),
        );
    }

    fn active(&self) -> bool {
        let config = self.config.safe_lock();
        config.enabled && config.paused_until <= now()
    }

    /// Writes or removes the dnsmasq drop-ins to match the wanted state;
    /// restarts dnsmasq only when something changed.
    fn apply(&self) {
        let want = self.active() && Path::new(&format!("{DIR}/list.conf")).exists();
        let have = Path::new(CONF_DNSMASQ).exists();
        let logging = Path::new(CONF_LOG).exists();
        let enabled = self.config.safe_lock().enabled;
        let mut changed = false;

        if want && !have {
            let allow: HashSet<String> = self
                .config
                .safe_lock()
                .allow
                .iter()
                .map(|d| d.to_ascii_lowercase())
                .collect();
            let list = std::fs::read_to_string(format!("{DIR}/list.conf")).unwrap_or_default();
            let mut out = String::with_capacity(list.len());
            out.push_str("# OpenUI ad blocking (generated)\n");
            for domain in list.lines().filter(|d| !allow.contains(*d)) {
                out.push_str("local=/");
                out.push_str(domain);
                out.push_str("/\n");
            }
            let _ = std::fs::create_dir_all("/tmp/dnsmasq.d");
            if std::fs::write(CONF_DNSMASQ, out).is_ok() {
                changed = true;
            }
        } else if !want && have {
            let _ = std::fs::remove_file(CONF_DNSMASQ);
            changed = true;
        }

        // Query logging only while the feature is on (also while paused, for the chart).
        if enabled && !logging {
            let _ = std::fs::write(LOG_FILE, "");
            let _ = std::process::Command::new("chown")
                .args(["nobody", LOG_FILE])
                .bounded_output();
            let _ = std::fs::write(CONF_LOG, format!("log-queries\nlog-facility={LOG_FILE}\n"));
            changed = true;
        } else if !enabled && logging {
            let _ = std::fs::remove_file(CONF_LOG);
            let _ = std::fs::remove_file(LOG_FILE);
            changed = true;
        }

        if changed {
            eprintln!(
                "[adblock] {}",
                if want {
                    "blocking on"
                } else if enabled {
                    "paused"
                } else {
                    "off"
                }
            );
            restart_dnsmasq();
        }
    }

    /// Downloads the block list and keeps only well-formed domain names.
    fn update_list(&self) -> Result<usize, String> {
        let sources = {
            let config = self.config.safe_lock();
            if config.sources.is_empty() {
                DEFAULT_SOURCES.iter().map(|s| s.to_string()).collect()
            } else {
                config.sources.clone()
            }
        };
        let mut last = String::from("no source");
        for url in sources {
            let body = match download(&url) {
                Ok(body) => body,
                Err(e) => {
                    last = format!("{url}: {e}");
                    continue;
                }
            };
            let mut set: Vec<String> = Vec::new();
            let mut seen = HashSet::new();
            for line in body.lines() {
                let line = line.trim();
                // dnsmasq forms: address=/d/, address=/d/0.0.0.0, local=/d/, server=/d/;
                // also plain domains.
                let domain = if let Some(rest) = line
                    .strip_prefix("address=/")
                    .or_else(|| line.strip_prefix("local=/"))
                    .or_else(|| line.strip_prefix("server=/"))
                {
                    rest.split('/').next().unwrap_or("")
                } else if !line.starts_with('#') && !line.contains(' ') && !line.contains('=') {
                    line
                } else {
                    ""
                };
                let domain = domain.trim_start_matches('.').to_ascii_lowercase();
                if valid_domain(&domain) && seen.insert(domain.clone()) {
                    set.push(domain);
                }
            }
            if set.len() < 1000 {
                last = format!("{url}: only {} domains", set.len());
                continue;
            }
            let _ = std::fs::create_dir_all(DIR);
            let tmp = format!("{DIR}/list.conf.tmp");
            std::fs::write(&tmp, set.join("\n")).map_err(|e| e.to_string())?;
            std::fs::rename(&tmp, format!("{DIR}/list.conf")).map_err(|e| e.to_string())?;
            let meta = ListMeta {
                domains: set.len(),
                updated_at: now(),
                source: url.clone(),
            };
            let _ = crate::storage::atomic_write(
                Path::new(&format!("{DIR}/list.json")),
                serde_json::to_string(&meta).unwrap_or_default().as_bytes(),
            );
            *self.meta.safe_lock() = meta;
            // Force a rewrite of the dnsmasq file with the new list.
            let _ = std::fs::remove_file(CONF_DNSMASQ);
            self.apply();
            eprintln!("[adblock] list updated: {} domains from {url}", set.len());
            return Ok(set.len());
        }
        Err(last)
    }

    fn refresh_in_background(self: &Arc<Self>) {
        {
            let mut updating = self.updating.safe_lock();
            if *updating {
                return;
            }
            *updating = true;
        }
        let me = Arc::clone(self);
        let _ = crate::system::try_spawn_named("adblock-update", move || {
            let result = me.update_list();
            *me.last_error.safe_lock() = result.err();
            *me.updating.safe_lock() = false;
        });
    }

    /// Reads and empties the dnsmasq query log, folding it into hourly buckets.
    fn ingest_log(&self) {
        let Ok(mut file) = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(LOG_FILE)
        else {
            return;
        };
        // Read raw bytes (non-UTF-8 lines from the firmware must not abort the
        // read and leave the log growing forever), then truncate in one step.
        let mut bytes = Vec::new();
        if file.read_to_end(&mut bytes).is_err() || bytes.is_empty() {
            return;
        }
        let _ = file.set_len(0);
        let _ = file.seek(SeekFrom::Start(0));
        let text = String::from_utf8_lossy(&bytes);

        let hour_start = now() / 3600 * 3600;
        let mut hours = self.hours.safe_lock();
        if hours.last().map(|h| h.start) != Some(hour_start) {
            hours.push(Hour {
                start: hour_start,
                ..Default::default()
            });
        }
        hours.retain(|h| h.start + 24 * 3600 > hour_start);
        let hour = hours.last_mut().expect("pushed above");

        for line in text.lines() {
            // "...dnsmasq[123]: query[A] example.com from 192.168.0.100"
            // "...dnsmasq[123]: config ads.example.com is NXDOMAIN"
            let Some((_, message)) = line.split_once("]: ") else {
                continue;
            };
            if let Some(rest) = message.strip_prefix("query[") {
                // "A] example.com from 192.168.0.100"
                let rest = rest.split_once("] ").map(|(_, r)| r).unwrap_or("");
                let mut parts = rest.split_whitespace();
                let _name = parts.next();
                if let (Some("from"), Some(ip)) = (parts.next(), parts.next()) {
                    if ip != "127.0.0.1" && ip != "::1" && ip != self.router_ip.as_str() {
                        hour.queries += 1;
                        if hour.clients.len() < 512 {
                            hour.clients.insert(ip.to_string());
                        }
                    }
                }
            } else if let Some(rest) = message.strip_prefix("config ") {
                if let Some(name) = rest
                    .strip_suffix(" is NXDOMAIN")
                    .or_else(|| rest.strip_suffix(" is NODATA"))
                {
                    hour.blocked += 1;
                    if hour.top.len() < 2000 || hour.top.contains_key(name) {
                        *hour.top.entry(name.to_string()).or_insert(0) += 1;
                    }
                }
            }
        }
    }

    pub fn start(self: &Arc<Self>) {
        let me = Arc::clone(self);
        let _ = crate::system::try_spawn_named("adblock", move || {
            std::thread::sleep(Duration::from_secs(20));
            me.apply();
            let mut last_check = 0u64;
            loop {
                // Refresh the list daily (and right away when on without one).
                let (enabled, missing, stale) = {
                    let config = me.config.safe_lock();
                    let meta = me.meta.safe_lock();
                    (
                        config.enabled,
                        !Path::new(&format!("{DIR}/list.conf")).exists(),
                        now().saturating_sub(meta.updated_at) > REFRESH_SECS,
                    )
                };
                if enabled && (missing || stale) && now().saturating_sub(last_check) > 600 {
                    last_check = now();
                    me.refresh_in_background();
                }
                // A pause that ran out turns blocking back on; dnsmasq restarts by
                // others (firmware) lose nothing because the files live in /tmp/dnsmasq.d.
                {
                    let mut config = me.config.safe_lock();
                    if config.paused_until != 0 && config.paused_until <= now() {
                        config.paused_until = 0;
                        drop(config);
                        me.save();
                    }
                }
                me.apply();
                me.ingest_log();
                std::thread::sleep(Duration::from_secs(5));
            }
        });
    }

    // ---- HTTP API ----

    /// GET /api/adblock/status
    pub fn status(&self) -> (u16, Value) {
        self.ingest_log();
        let config = self.config.safe_lock().clone();
        let meta = self.meta.safe_lock().clone();
        let hours = self.hours.safe_lock().clone();
        let start = now() / 3600 * 3600;

        let mut hourly = Vec::new();
        for i in (0..24).rev() {
            let slot = start - i * 3600;
            let hour = hours.iter().find(|h| h.start == slot);
            hourly.push(json!({
                "start": slot,
                "queries": hour.map(|h| h.queries).unwrap_or(0),
                "blocked": hour.map(|h| h.blocked).unwrap_or(0),
            }));
        }

        let queries: u64 = hours.iter().map(|h| h.queries).sum();
        let blocked: u64 = hours.iter().map(|h| h.blocked).sum();
        let clients: HashSet<&String> = hours.iter().flat_map(|h| h.clients.iter()).collect();
        let mut top: HashMap<&String, u64> = HashMap::new();
        for hour in &hours {
            for (domain, count) in &hour.top {
                *top.entry(domain).or_insert(0) += count;
            }
        }
        let mut top: Vec<(&String, u64)> = top.into_iter().collect();
        top.sort_by(|a, b| b.1.cmp(&a.1));
        let recent_clients = hours.last().map(|h| h.clients.len()).unwrap_or(0);

        (
            200,
            json!({"ok": true, "data": {
                "enabled": config.enabled,
                "active": self.active() && Path::new(CONF_DNSMASQ).exists(),
                "paused_until": if config.paused_until > now() { config.paused_until } else { 0 },
                "allow": config.allow,
                "list": {
                    "domains": meta.domains,
                    "updated_at": meta.updated_at,
                    "source": meta.source,
                    "updating": *self.updating.safe_lock(),
                },
                "stats": {
                    "queries_24h": queries,
                    "blocked_24h": blocked,
                    "block_rate": if queries > 0 { blocked as f64 / queries as f64 } else { 0.0 },
                    "devices_24h": clients.len(),
                    "devices_now": recent_clients,
                    "hourly": hourly,
                    "top": top.iter().take(10)
                        .map(|(domain, count)| json!({"domain": domain, "count": count}))
                        .collect::<Vec<_>>(),
                },
                "last_error": *self.last_error.safe_lock(),
            }}),
        )
    }

    /// PUT /api/adblock/config — {"enabled"?: bool, "allow"?: [domains], "sources"?: [urls]}
    pub fn config_set(self: &Arc<Self>, body: &[u8]) -> (u16, Value) {
        let parsed: Value = match serde_json::from_slice(body) {
            Ok(value) => value,
            Err(e) => {
                return (
                    400,
                    json!({"ok": false, "error": format!("invalid JSON: {e}")}),
                )
            }
        };
        {
            let mut config = self.config.safe_lock();
            if let Some(enabled) = parsed["enabled"].as_bool() {
                config.enabled = enabled;
                if !enabled {
                    config.paused_until = 0;
                }
            }
            if let Some(list) = parsed["allow"].as_array() {
                config.allow = list
                    .iter()
                    .filter_map(|d| d.as_str())
                    .map(|d| d.trim().to_ascii_lowercase())
                    .filter(|d| valid_domain(d))
                    .collect();
                // Rewrite the drop-in without the allowed names.
                let _ = std::fs::remove_file(CONF_DNSMASQ);
            }
            if let Some(list) = parsed["sources"].as_array() {
                config.sources = list
                    .iter()
                    .filter_map(|u| u.as_str())
                    .filter(|u| u.starts_with("https://"))
                    .map(str::to_string)
                    .collect();
            }
        }
        self.save();
        if self.config.safe_lock().enabled && !Path::new(&format!("{DIR}/list.conf")).exists() {
            self.refresh_in_background();
        }
        self.apply();
        self.status()
    }

    /// POST /api/adblock/pause — {"minutes": n} or {"until": unix seconds}
    pub fn pause(&self, body: &[u8]) -> (u16, Value) {
        let parsed: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
        let until = parsed["until"]
            .as_u64()
            .or_else(|| parsed["minutes"].as_u64().map(|m| now() + m * 60))
            .unwrap_or(0);
        if until <= now() || until > now() + 7 * 86_400 {
            return (
                400,
                json!({"ok": false, "error": "pause must end within 7 days"}),
            );
        }
        self.config.safe_lock().paused_until = until;
        self.save();
        self.apply();
        self.status()
    }

    /// POST /api/adblock/resume
    pub fn resume(&self) -> (u16, Value) {
        self.config.safe_lock().paused_until = 0;
        self.save();
        self.apply();
        self.status()
    }

    /// POST /api/adblock/update
    pub fn update(self: &Arc<Self>) -> (u16, Value) {
        self.refresh_in_background();
        (200, json!({"ok": true, "data": {"updating": true}}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_validation_rejects_hostile_entries() {
        assert!(valid_domain("ads.example.com"));
        assert!(valid_domain("a-b_c.example.co.uk"));
        assert!(!valid_domain(""));
        assert!(!valid_domain("nodot"));
        assert!(!valid_domain("space in.name"));
        assert!(!valid_domain("slash/name.com"));
        assert!(!valid_domain(&"x".repeat(254)));
    }

    #[test]
    fn list_parsing_accepts_every_dnsmasq_form() {
        let body = "# comment\n\
                    address=/ads.example.com/\n\
                    local=/tracker.example.net/0.0.0.0\n\
                    server=/metrics.example.org/\n\
                    plain.example.io\n\
                    .leading.dot.example\n\
                    bad entry with spaces\n";
        let mut set: Vec<String> = Vec::new();
        let mut seen = HashSet::new();
        for line in body.lines() {
            let line = line.trim();
            let domain = if let Some(rest) = line
                .strip_prefix("address=/")
                .or_else(|| line.strip_prefix("local=/"))
                .or_else(|| line.strip_prefix("server=/"))
            {
                rest.split('/').next().unwrap_or("")
            } else if !line.starts_with('#') && !line.contains(' ') && !line.contains('=') {
                line
            } else {
                ""
            };
            let domain = domain.trim_start_matches('.').to_ascii_lowercase();
            if valid_domain(&domain) && seen.insert(domain.clone()) {
                set.push(domain);
            }
        }
        assert_eq!(
            set,
            [
                "ads.example.com",
                "tracker.example.net",
                "metrics.example.org",
                "plain.example.io",
                "leading.dot.example",
            ]
        );
    }

    #[test]
    fn pause_window_is_bounded() {
        let adblock = AdBlock {
            config: Mutex::new(Config::default()),
            meta: Mutex::new(ListMeta::default()),
            hours: Mutex::new(Vec::new()),
            last_error: Mutex::new(None),
            updating: Mutex::new(false),
            router_ip: "192.168.0.1".into(),
        };
        let (status, _) = adblock.pause(br#"{"minutes":0}"#);
        assert_eq!(status, 400);
        let (status, _) = adblock.pause(br#"{"minutes":20000}"#);
        assert_eq!(status, 400);
    }
}
