#!/bin/sh
# 首次安装 u60-voiced 语音守护到 ZTE U60 Pro（原厂 B31 固件，需已能 SSH 登录设备）。
#
# 用法:
#   sh voice/scripts/install-voice.sh [gateway] [ssh_port]
# 默认 gateway=192.168.0.1，ssh_port=2222；也可用环境变量 ZTE_GATEWAY / ZTE_SSH_PORT。
#
# 幂等：可重复执行。会覆盖 /data/bin/u60-voiced 与 /etc/init.d/u60-voiced.init，
# 但不会改动已有的 /data/u60_voice/voice.json（SIP 账号密码保持原样）。
set -eu

GATEWAY="${1:-${ZTE_GATEWAY:-192.168.0.1}}"
SSH_PORT="${2:-${ZTE_SSH_PORT:-2222}}"
ROOT_DIR=$(cd "$(dirname "$0")/.." && pwd)
BIN="$ROOT_DIR/u60-voiced/u60-voiced"
INIT="$ROOT_DIR/scripts/u60-voiced.init"

[ -x "$BIN" ] || { echo "缺少可执行文件: $BIN" >&2; exit 1; }
[ -f "$INIT" ] || { echo "缺少启动脚本: $INIT" >&2; exit 1; }

SSH="ssh -p $SSH_PORT -o StrictHostKeyChecking=no -o ConnectTimeout=8 root@$GATEWAY"

echo "[1/6] 检查 SSH 连通性..."
$SSH "echo ok" >/dev/null 2>&1 || {
	echo "SSH 不可达: $GATEWAY:$SSH_PORT（先确认已开启 dropbear，见仓库 setup.sh）" >&2
	exit 1
}

echo "[2/6] 推送二进制到 /data/bin/u60-voiced ..."
cat "$BIN" | $SSH "cat > /data/bin/u60-voiced && chmod 755 /data/bin/u60-voiced"

echo "[3/6] 安装开机自启脚本 ..."
cat "$INIT" | $SSH "cat > /etc/init.d/u60-voiced.init && chmod 755 /etc/init.d/u60-voiced.init"

echo "[4/6] 防火墙放行 5060/16384（写 firewall.user 并立即生效）..."
$SSH '
	grep -q "u60-voiced SIP/RTP" /etc/firewall.user 2>/dev/null || cat >> /etc/firewall.user <<"EOF"

# u60-voiced SIP/RTP (LAN only)
iptables -I INPUT -i br-lan -p udp --dport 5060 -j ACCEPT
iptables -I INPUT -i br-lan -p udp --dport 16384 -j ACCEPT
EOF
	for p in 5060 16384; do
		iptables -C INPUT -i br-lan -p udp --dport $p -j ACCEPT 2>/dev/null || \
			iptables -I INPUT -i br-lan -p udp --dport $p -j ACCEPT 2>/dev/null
	done
'

echo "[5/6] 创建数据目录并启动服务 ..."
$SSH '
	mkdir -p /data/u60_voice/voicemail
	/etc/init.d/u60-voiced.init enable 2>/dev/null || true
	/etc/init.d/u60-voiced.init restart 2>/dev/null || /etc/init.d/u60-voiced.init start
'

echo "[6/6] 验证 ..."
$SSH '
	sleep 6
	echo "--- 进程 ---"
	ps | grep "[u]60-voiced" | head -2
	echo "--- 端口 ---"
	netstat -lnup 2>/dev/null | grep -E ":5060 |:16384 " || true
	echo "--- 状态 ---"
	/data/bin/u60-voiced ctl "{\"cmd\":\"status\"}" 2>/dev/null | tr "," "\n" | \
		grep -E "hal_ready|ims_registered|sip_registered|sip_port|sip_user|sip_pass" | head -6
'

echo
echo "完成。SIP 配置见: $SSH 'cat /data/u60_voice/voice.json'"
echo "Linphone 注册: 用户名 1001 / 密码见 voice.json 的 sip_pass / 域名 $GATEWAY / UDP 5060"
