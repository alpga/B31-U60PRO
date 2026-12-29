//! 读取 SIM 卡的 EF_DIR，回答"这张卡上有没有 SIM Toolkit 应用"；并提供
//! 原始 ENVELOPE 下发与物理槽位查询。移植自 U60Pro-OpenUI 的 sim_dir.rs，
//! 底层改用本仓库的 QRTR UIM 客户端（qrtr_uim::UimClient）。

use std::time::{Duration, Instant};

use euicc::Apdu;
use serde_json::{json, Value};

use crate::handlers::AppState;
use crate::qrtr_uim::{hex_upper, UimClient};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
/// USIM 应用：在逻辑通道上读，因为调制解调器拒绝基本通道上的 APDU
/// （QMI 回 OPERATION_NOT_SUPPORTED）。
const USIM_AID: [u8; 7] = [0xA0, 0x00, 0x00, 0x00, 0x87, 0x10, 0x02];

fn connect() -> Result<UimClient, String> {
    let (node, slot) = crate::esim::card_target()?;
    UimClient::connect(node, slot, CONNECT_TIMEOUT, Instant::now() + COMMAND_TIMEOUT)
}

/// 发一条 APDU，返回 (响应体, 状态字)。
fn apdu(card: &mut UimClient, command: &[u8]) -> Result<(Vec<u8>, u16), String> {
    let data = card.transmit(command).map_err(|e| format!("{e}"))?;
    if data.len() < 2 {
        return Err("APDU 响应过短".into());
    }
    let split = data.len() - 2;
    let sw = u16::from_be_bytes([data[split], data[split + 1]]);
    Ok((data[..split].to_vec(), sw))
}

fn select(card: &mut UimClient, file: &[u8]) -> Result<u16, String> {
    let mut command = vec![0xA0, 0xA4, 0x00, 0x00, file.len() as u8];
    command.extend_from_slice(file);
    apdu(card, &command).map(|(_, sw)| sw)
}

/// BER-TLV 缓冲区里第一个 `tag` 的值。
fn tag_value<'a>(body: &'a [u8], tag: u8) -> Option<&'a [u8]> {
    let mut index = 0;
    while index + 2 <= body.len() {
        let current = body[index];
        let mut length = body[index + 1] as usize;
        let mut header = 2;
        if length == 0x81 {
            length = *body.get(index + 2)? as usize;
            header = 3;
        }
        let start = index + header;
        let end = start.checked_add(length)?;
        if end > body.len() {
            return None;
        }
        if current == tag {
            return Some(&body[start..end]);
        }
        index = end;
    }
    None
}

/// EF_DIR 在 MF 下，逻辑通道够不到；改为尝试打开 STK 应用本身来探测。
/// 能打开通道即说明 applet 存在。
fn probe_stk(card: &mut UimClient) -> (bool, String) {
    let stk = [0xA0u8, 0x00, 0x00, 0x00, 0x09];
    match card.open_channel(&stk) {
        Ok(channel) => {
            card.close_channel(channel);
            (true, String::new())
        }
        Err(e) => (false, format!("{e}")),
    }
}

fn read_dir(card: &mut UimClient) -> Result<(Vec<String>, Vec<String>), String> {
    if select(card, &[0x2F, 0x00])? != 0x9000 {
        return Err("无法选择 EF_DIR".into());
    }
    let mut aids = Vec::new();
    let mut labels = Vec::new();
    for record in 1..=8u8 {
        match apdu(card, &[0xA0, 0xB2, record, 0x04, 0x00]) {
            Ok((body, 0x9000)) => {
                if let Some(aid) = tag_value(&body, 0x4F) {
                    aids.push(hex_upper(aid));
                }
                if let Some(label) = tag_value(&body, 0x50) {
                    labels.push(String::from_utf8_lossy(label).to_string());
                }
            }
            _ => break,
        }
    }
    Ok((aids, labels))
}

/// GET /api/sim/ef-dir — 卡上列出的应用（AID / 标签 / 是否有 STK applet）。
pub fn sim_ef_dir(_state: &AppState) -> (u16, Value) {
    let mut card = match connect() {
        Ok(card) => card,
        Err(e) => return (503, json!({"ok": false, "error": e})),
    };
    let (stk, stk_error) = probe_stk(&mut card);
    let channel = match card.open_channel(&USIM_AID) {
        Ok(channel) => channel,
        Err(e) => {
            return (
                200,
                json!({"ok": true, "data": {
                    "aids": [],
                    "labels": [],
                    "stk_applet": stk,
                    "stk_error": stk_error,
                    "note": format!("USIM 通道不可用: {e}"),
                }}),
            )
        }
    };
    let result = read_dir(&mut card);
    card.close_channel(channel);
    let (aids, labels, note) = match result {
        Ok((aids, labels)) => (aids, labels, String::new()),
        Err(e) => (Vec::new(), Vec::new(), e),
    };
    (
        200,
        json!({"ok": true, "data": {
            "aids": aids,
            "labels": labels,
            "stk_applet": stk,
            "stk_error": stk_error,
            "note": note,
        }}),
    )
}

/// POST /api/sim/envelope — 在 USIM 逻辑通道上发一条原始 ENVELOPE（80 C2），
/// 返回卡片的应答。用于直接驱动 SIM Toolkit（USIM 用 ENVELOPE 交换主动命令）。
pub fn sim_envelope(_state: &AppState, body: &[u8]) -> (u16, Value) {
    let parsed: Value = match serde_json::from_slice(body) {
        Ok(value) => value,
        Err(_) => return (400, json!({"ok": false, "error": "无效的 JSON"})),
    };
    let data = match parsed["data"].as_str() {
        Some(text) => text,
        None => return (400, json!({"ok": false, "error": "需要 data（十六进制）"})),
    };
    if data.len() % 2 != 0 {
        return (400, json!({"ok": false, "error": "data 必须是十六进制"}));
    }
    let bytes: Vec<u8> = match (0..data.len() / 2)
        .map(|i| u8::from_str_radix(&data[i * 2..i * 2 + 2], 16))
        .collect::<Result<_, _>>()
    {
        Ok(bytes) => bytes,
        Err(_) => return (400, json!({"ok": false, "error": "data 必须是十六进制"})),
    };
    if bytes.is_empty() || bytes.len() > 255 {
        return (400, json!({"ok": false, "error": "data 长度必须为 1–255 字节"}));
    }
    let mut card = match connect() {
        Ok(card) => card,
        Err(e) => return (503, json!({"ok": false, "error": e})),
    };
    let channel = match card.open_channel(&USIM_AID) {
        Ok(channel) => channel,
        Err(e) => {
            return (
                503,
                json!({"ok": false, "error": format!("无法打开 USIM 通道: {e}")}),
            )
        }
    };
    let mut command = vec![0x80, 0xC2, 0x00, 0x00, bytes.len() as u8];
    command.extend_from_slice(&bytes);
    command.push(0x00);
    let result = apdu(&mut card, &command);
    card.close_channel(channel);
    match result {
        Ok((payload, sw)) => (
            200,
            json!({"ok": true, "data": {
                "status": format!("{sw:04X}"),
                "response": hex_upper(&payload),
            }}),
        ),
        Err(e) => (503, json!({"ok": false, "error": e})),
    }
}

/// GET /api/sim/slots — 每个物理槽位的卡状态、ICCID 与是否 eUICC。
pub fn sim_slots(_state: &AppState) -> (u16, Value) {
    let mut card = match connect() {
        Ok(card) => card,
        Err(e) => return (503, json!({"ok": false, "error": e})),
    };
    let slots = match card.slot_status() {
        Ok(slots) => slots,
        Err(e) => return (503, json!({"ok": false, "error": e})),
    };
    let list: Vec<Value> = slots
        .iter()
        .map(|slot| {
            json!({
                "logical": slot.logical,
                "present": slot.present,
                "active": slot.active,
                "iccid": slot.iccid,
                "euicc": slot.euicc,
                "eid": slot.eid,
            })
        })
        .collect();
    (200, json!({"ok": true, "data": {"slots": list}}))
}
