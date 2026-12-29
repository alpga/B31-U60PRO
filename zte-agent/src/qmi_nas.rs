//! QMI NAS "Set System Selection Preference" (0x0033) over QRTR.
//!
//! POST /api/modem/usage switches the modem between voice-centric (1) and
//! data-centric (2) usage preference. A data-centric modem does not ask the
//! network for IMS voice; voice-centric is needed for VoNR/VoLTE. Ported from
//! U60Pro-OpenUI's modem_pref.rs, with the TLV layout verified on the device
//! by u60-voiced:
//!   0x17 len 1  Change Duration = 1 (Permanent)
//!   0x21 len 4  Usage Preference (u32 LE: 1 = voice, 2 = data)
//!   0x23 len 4  Voice Domain Preference (u32 LE, optional)

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::handlers::AppState;
use crate::qrtr_uim::{check_result, decode, encode};

const AF_QIPCRTR: libc::c_int = 42;
#[cfg(target_os = "linux")]
const SOCK_FLAGS: libc::c_int = libc::SOCK_DGRAM | libc::SOCK_CLOEXEC;
#[cfg(not(target_os = "linux"))]
const SOCK_FLAGS: libc::c_int = libc::SOCK_DGRAM;
const QRTR_PORT_CTRL: u32 = 0xFFFF_FFFE;
const QRTR_TYPE_NEW_SERVER: u32 = 4;
const QRTR_TYPE_NEW_LOOKUP: u32 = 10;

const QMI_SERVICE_NAS: u32 = 0x03;
const QMI_REQUEST: u8 = 0x00;
const QMI_RESPONSE: u8 = 0x02;
const NAS_SET_SYSTEM_SELECTION: u16 = 0x0033;
const TIMEOUT: Duration = Duration::from_secs(10);

#[repr(C)]
#[derive(Clone, Copy)]
struct SockaddrQrtr {
    sq_family: libc::sa_family_t,
    sq_node: u32,
    sq_port: u32,
}

fn os_err(what: &str) -> String {
    format!("{what}: {}", io::Error::last_os_error())
}

fn le32(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

fn send_to(fd: &OwnedFd, node: u32, port: u32, buf: &[u8]) -> Result<(), String> {
    let addr = SockaddrQrtr {
        sq_family: AF_QIPCRTR as libc::sa_family_t,
        sq_node: node,
        sq_port: port,
    };
    // SAFETY: valid buffer and a sockaddr_qrtr of the declared size.
    let n = unsafe {
        libc::sendto(
            fd.as_raw_fd(),
            buf.as_ptr().cast(),
            buf.len(),
            0,
            (&addr as *const SockaddrQrtr).cast(),
            std::mem::size_of::<SockaddrQrtr>() as libc::socklen_t,
        )
    };
    if n < 0 {
        return Err(os_err("QRTR 发送"));
    }
    Ok(())
}

fn recv_from(fd: &OwnedFd, buf: &mut [u8], deadline: Instant) -> Result<(usize, u32, u32), String> {
    let left = deadline.saturating_duration_since(Instant::now());
    let mut pfd = libc::pollfd {
        fd: fd.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let ms = left.as_millis().min(i32::MAX as u128) as libc::c_int;
    // SAFETY: one valid pollfd.
    let ready = unsafe { libc::poll(&mut pfd, 1, ms) };
    if ready < 0 {
        return Err(os_err("QRTR 轮询"));
    }
    if ready == 0 {
        return Err("调制解调器未及时应答".into());
    }
    // SAFETY: zeroed sockaddr_qrtr is a valid value for the kernel to fill.
    let mut addr: SockaddrQrtr = unsafe { std::mem::zeroed() };
    let mut alen = std::mem::size_of::<SockaddrQrtr>() as libc::socklen_t;
    // SAFETY: valid buffer, address storage and length.
    let n = unsafe {
        libc::recvfrom(
            fd.as_raw_fd(),
            buf.as_mut_ptr().cast(),
            buf.len(),
            0,
            (&mut addr as *mut SockaddrQrtr).cast(),
            &mut alen,
        )
    };
    if n < 0 {
        return Err(os_err("QRTR 接收"));
    }
    Ok((n as usize, addr.sq_node, addr.sq_port))
}

fn lookup_nas() -> Result<(OwnedFd, u32, u32), String> {
    // SAFETY: plain socket call; the fd is owned immediately.
    let raw = unsafe { libc::socket(AF_QIPCRTR, SOCK_FLAGS, 0) };
    if raw < 0 {
        return Err(os_err("QRTR 套接字"));
    }
    // SAFETY: `raw` is a fresh, valid descriptor.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    // SAFETY: zeroed sockaddr_qrtr for getsockname to fill.
    let mut local: SockaddrQrtr = unsafe { std::mem::zeroed() };
    let mut alen = std::mem::size_of::<SockaddrQrtr>() as libc::socklen_t;
    // SAFETY: valid address storage and length.
    if unsafe {
        libc::getsockname(
            fd.as_raw_fd(),
            (&mut local as *mut SockaddrQrtr).cast(),
            &mut alen,
        )
    } < 0
    {
        return Err(os_err("QRTR getsockname"));
    }
    let mut lookup = Vec::with_capacity(20);
    for v in [QRTR_TYPE_NEW_LOOKUP, QMI_SERVICE_NAS, 0, 0, 0] {
        lookup.extend(v.to_le_bytes());
    }
    send_to(&fd, local.sq_node, QRTR_PORT_CTRL, &lookup)?;
    let deadline = Instant::now() + TIMEOUT;
    let mut buf = [0u8; 64];
    loop {
        let (n, _, from_port) = recv_from(&fd, &mut buf, deadline)?;
        if from_port != QRTR_PORT_CTRL || n < 20 || le32(&buf, 0) != QRTR_TYPE_NEW_SERVER {
            continue;
        }
        let (service, s_node, s_port) = (le32(&buf, 4), le32(&buf, 12), le32(&buf, 16));
        if service == 0 && s_node == 0 && s_port == 0 {
            break; // end of the current list
        }
        if service == QMI_SERVICE_NAS {
            return Ok((fd, s_node, s_port));
        }
    }
    Err("QRTR 节点上没有 NAS 服务".into())
}

fn request(
    fd: &OwnedFd,
    node: u32,
    port: u32,
    txn: u16,
    msg_id: u16,
    tlvs: &[(u8, &[u8])],
) -> Result<(), String> {
    send_to(fd, node, port, &encode(QMI_REQUEST, txn, msg_id, tlvs))?;
    let deadline = Instant::now() + TIMEOUT;
    let mut buf = vec![0u8; 65536];
    loop {
        let (n, from_node, from_port) = recv_from(fd, &mut buf, deadline)?;
        if from_node != node || from_port != port {
            continue;
        }
        let Some(m) = decode(&buf[..n]) else {
            continue;
        };
        if m.kind != QMI_RESPONSE || m.txn != txn || m.msg_id != msg_id {
            continue;
        }
        check_result(&m.tlvs)?;
        return Ok(());
    }
}

/// POST /api/modem/usage — {"usage":"voice"|"data", "voice_domain":"cs"|"ps"|"cs-preferred"|"ps-preferred"}
pub fn set_usage(_state: &AppState, body: &[u8]) -> (u16, Value) {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(value) => value,
        Err(_) => return (400, json!({"ok": false, "error": "无效的 JSON"})),
    };
    let (usage, name) = match parsed["usage"].as_str() {
        Some("voice") => (1u32, "voice"),
        Some("data") => (2u32, "data"),
        _ => return (400, json!({"ok": false, "error": "usage 必须是 voice 或 data"})),
    };
    let mut owned: Vec<(u8, Vec<u8>)> = vec![
        (0x17, vec![1u8]),                    // Change Duration: Permanent
        (0x21, usage.to_le_bytes().to_vec()), // Usage Preference
    ];
    if let Some(domain) = parsed["voice_domain"].as_str() {
        // 0 = CS only, 1 = PS only, 2 = CS preferred, 3 = PS preferred.
        let value = match domain {
            "cs" => 0u32,
            "ps" => 1u32,
            "cs-preferred" => 2u32,
            "ps-preferred" => 3u32,
            _ => {
                return (
                    400,
                    json!({"ok": false, "error": "voice_domain 必须是 cs、ps、cs-preferred 或 ps-preferred"}),
                )
            }
        };
        owned.push((0x23, value.to_le_bytes().to_vec()));
    }
    let (fd, node, port) = match lookup_nas() {
        Ok(found) => found,
        Err(e) => return (503, json!({"ok": false, "error": e})),
    };
    let refs: Vec<(u8, &[u8])> = owned.iter().map(|(t, v)| (*t, v.as_slice())).collect();
    match request(&fd, node, port, 1, NAS_SET_SYSTEM_SELECTION, &refs) {
        Ok(()) => {
            eprintln!("[modem] NAS usage_pref -> {name}");
            (
                200,
                json!({"ok": true, "data": {"usage": name, "applied": true}}),
            )
        }
        Err(e) => (503, json!({"ok": false, "error": e})),
    }
}
