# u60-voiced — U60 Pro 语音守护（VoNR/VoLTE + SIP/RTP 桥接）

在 ZTE U60 Pro（MU5250，原厂 B31 固件）上把基带语音接到局域网 SIP 软电话（Linphone）。
独立于 `zte-agent`，自带 SIP 服务器、RTP 引擎、QAHW 音频桥和语音信箱。

## 目录

```
voice/
├── u60-voiced/
│   ├── u60-voiced.c     # 终版源码（含 μ-law 修复、CANCEL 修复、注册持久化、data-centric）
│   └── u60-voiced       # aarch64 交叉编译产物（96 KB）
├── scripts/
│   ├── install-voice.sh # 首次安装（推送 + init + 防火墙 + 启动 + 验证）
│   └── u60-voiced.init  # /etc/init.d 开机自启（procd，等待 /data 与 agm_server）
└── README.md
```

## 架构

```
运营商 VoNR/VoLTE 来电
  → 基带 → QAHW 语音流（u60-voiced 通过 libqahw.so 打开）
  → 8 kHz PCM 双向桥（SIP/RTP，G.711 PCMU）
  → iPhone Linphone（局域网注册 1001，UDP 5060）
```

- 主语音流 `type=15 / dir=2 / vsid` + 采集流 `type=12` + 播放流 `type=5`，三条流同时持有。
- SIP 端口 `5060/UDP`，RTP 端口 `16384/UDP`（仅局域网，INPUT 默认 DROP，需放行）。
- 来电时向已注册的软电话发 INVITE 振铃；接通后双向通话；未接通挂断发 CANCEL，接通挂断发 BYE。
- 语音信箱（`vm_enabled`）默认关闭；开启后来电无人接听按 `vm_ring_sec` 自动接听并录音。

## 安装

前提：设备已能 SSH（`ssh -p 2222 root@192.168.0.1`），原厂音频栈正常（`agm_server` / `csd_server` 在跑，
`/tmp/mbb_agm_server_ready` 存在）。

```sh
sh voice/scripts/install-voice.sh            # 默认 192.168.0.1:2222
# 或指定：sh voice/scripts/install-voice.sh 192.168.0.1 2222
```

脚本会：

1. 推送二进制到 `/data/bin/u60-voiced`
2. 写 `/etc/init.d/u60-voiced.init` 并 `enable`（S96，开机自启）
3. 在 `/etc/firewall.user` 追加 5060/16384 放行规则并立即生效
4. 启动服务并打印 `hal_ready / ims_registered / sip_registered` 验证

## 配置

`/data/u60_voice/voice.json`（首次启动自动生成，安装脚本不覆盖）：

| 字段 | 说明 |
|---|---|
| `sip_enabled` | 是否启用 SIP 服务器 |
| `sip_port` / `rtp_port` | 默认 5060 / 16384 |
| `sip_user` / `sip_pass` | Linphone 注册账号（默认 1001，密码见文件） |
| `vm_enabled` / `vm_ring_sec` | 语音信箱开关与振铃超时（秒） |
| `volume` | 通话音量 0–100 |

控制命令（本机执行）：

```sh
/data/bin/u60-voiced ctl '{"cmd":"status"}'
/data/bin/u60-voiced ctl '{"cmd":"set_config","vm_enabled":false}'
/data/bin/u60-voiced ctl '{"cmd":"hangup"}'
```

Linphone 端：用户名 `1001`，密码取 `voice.json` 的 `sip_pass`，域名 `192.168.0.1`，UDP `5060`，
音频编码只勾 `PCMU (8000 Hz)`。

## 已包含的修复（相对上游开源实现）

- **μ-law / A-law 编码器**：段号表修正，音质从"杂音"恢复为清晰语音。
- **CANCEL 的 Via branch**：复用 INVITE 的 branch（RFC 3261 §9.1），未接通挂断时软电话同步停止振铃。
- **SIP 注册持久化**：注册写入 `/data/u60_voice/sip_reg.json`，守护进程重启后自动恢复。
- **data-centric**：启动与每次通话结束后写 NAS `usage preference = data-centric`，避免语音优先模式长期锁死吞吐。
- **注册有效期**：授予 600 秒上限，减少软电话续注册抖动。

## 排障

- 日志：`/tmp/voiced.log`（`procd` 重定向）。
- 来电不响铃：确认 `sip_registered=true` 且 Linphone 在前台；`iptables -L INPUT -n | grep 5060`。
- 音频静音：确认 `csd_server` 是原厂 **ujail 单实例**（裸启动会破坏音频路由），
  `/etc/init.d/zte_ubus_bsp_audio restart` 可恢复。
- 通话后 5G-A 掉 5G：正常现象，设备屏幕关闭再打开一次"数据连接"即可恢复聚合。
- 重启后服务消失：`/etc/rc.local` 可能被原厂还原，检查 `ls /etc/rc.d/S96u60-voiced.init`。
