#!/usr/bin/env bash
# 受限 SSH 接收端:仅供本机 WSL 计划任务推送 v03_ai_radar.json 到 nginx 静态目录。
# 在 qh 的 /root/.ssh/authorized_keys 中通过 command="/usr/local/sbin/receive-v03-ai-radar",no-pty,...
# 绑定专用公钥:该密钥无法获取 shell、无法读写任何其他路径。
set -euo pipefail

DEST_DIR="/opt/futures-platform/smart-money/web"
DEST_FILE="$DEST_DIR/v03_ai_radar.json"
TMP_FILE="$(mktemp "$DEST_DIR/.v03_ai_radar.XXXXXX")"
trap 'rm -f "$TMP_FILE"' EXIT

mkdir -p "$DEST_DIR"
# 限制最大 2 MiB,防止异常大输入撑满磁盘
head -c 2097152 > "$TMP_FILE"

python3 - "$TMP_FILE" <<'PY'
import json
import sys
from pathlib import Path

p = Path(sys.argv[1])
raw = p.read_bytes()
if not raw or len(raw) >= 2097152:
    raise SystemExit("invalid payload size")
obj = json.loads(raw.decode("utf-8"))
if obj.get("schema") != "v03_website_radar_v1":
    raise SystemExit("unexpected schema")
if "latest_signal" not in obj or "validation_baseline" not in obj:
    raise SystemExit("missing required keys")
PY

# 权限写死 0644(见 PITFALLS:容器内非 root nginx 必须可读)
install -m 644 "$TMP_FILE" "$DEST_FILE.new"
mv -f "$DEST_FILE.new" "$DEST_FILE"
echo "V03_RADAR_RECEIVED $(wc -c < "$DEST_FILE") bytes"
