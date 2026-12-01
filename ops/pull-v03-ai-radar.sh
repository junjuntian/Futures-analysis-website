#!/usr/bin/env bash
# 定时从异地中转机拉取最新的 v03_ai_radar.json 并交由 receive-v03-ai-radar 校验落盘。
# 由 systemd timer (v03-ai-radar-pull.timer) 于工作日 00:53 / 12:16 UTC (08:53 / 20:16 BJT) 触发。
set -euo pipefail

REMOTE="root@172.104.107.155"
KEY="/root/.ssh/futures_offsite_backup"
TMP="$(mktemp /tmp/v03_pull.XXXXXX)"
trap 'rm -f "$TMP"' EXIT

if scp -q -i "$KEY" -o StrictHostKeyChecking=yes -o BatchMode=yes "$REMOTE:/var/tmp/v03_ai_radar.json" "$TMP" 2>/dev/null; then
  /usr/local/sbin/receive-v03-ai-radar < "$TMP"
fi
