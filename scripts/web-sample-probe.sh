#!/usr/bin/env bash
# W0 钉测：静态样本页 v3 面可见性探点（附录 v3 §10 裁决⑦：全 roster 面进样本）。
#
# 做法：起一次性静态服务器 → 无头 Chromium 渲染 index.html（app.js 注入动态行）→
# 对渲染后 DOM 断言五面与 12 个 roster namespace 面的语义节点存在 → 清理。
# 零第三方依赖（python3 http.server + 系统 chromium）。
#
# 用法：scripts/web-sample-probe.sh
# 退出码：0 = 全部面可见；1 = 缺面或渲染失败。

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SAMPLE_DIR="$REPO_ROOT/doc/appendix-web-sample"
PORT="${FR_SAMPLE_PROBE_PORT:-4199}"
WORK_DIR="$(mktemp -d /tmp/fr-web-sample-probe-XXXXXX)"
SERVER_PID=""

cleanup() {
  if [[ -n "$SERVER_PID" ]] && kill -0 "$SERVER_PID" 2>/dev/null; then
    kill "$SERVER_PID" 2>/dev/null || true
    wait "$SERVER_PID" 2>/dev/null || true
  fi
  rm -rf "$WORK_DIR"
}
trap cleanup EXIT

CHROMIUM="${FR_SAMPLE_PROBE_CHROMIUM:-}"
if [[ -z "$CHROMIUM" ]]; then
  for candidate in chromium chromium-browser google-chrome; do
    if command -v "$candidate" >/dev/null 2>&1; then
      CHROMIUM="$candidate"
      break
    fi
  done
fi
if [[ -z "$CHROMIUM" ]]; then
  echo "probe: no headless browser found (set FR_SAMPLE_PROBE_CHROMIUM)" >&2
  exit 1
fi

python3 -m http.server "$PORT" --bind 127.0.0.1 --directory "$SAMPLE_DIR" \
  >"$WORK_DIR/server.log" 2>&1 &
SERVER_PID=$!
for _ in $(seq 1 50); do
  if curl -s -o /dev/null "http://127.0.0.1:$PORT/index.html"; then break; fi
  sleep 0.1
done

"$CHROMIUM" --headless=new --disable-gpu --no-sandbox \
  --virtual-time-budget=6000 --dump-dom \
  "http://127.0.0.1:$PORT/index.html" >"$WORK_DIR/dom.html" 2>"$WORK_DIR/chrome.log" || {
    echo "probe: chromium failed; log head:" >&2
    head -20 "$WORK_DIR/chrome.log" >&2
    exit 1
  }

if ! grep -qi '<html' "$WORK_DIR/dom.html"; then
  echo "probe: rendered DOM is empty" >&2
  exit 1
fi

# 五面（附录 §10 W1-e 前置）
FIVE_FACES=(
  "planDock:planChip"            # plan 面板（输入行 chip）
  "planCards:planCards"          # plan 面板（turn 尾卡）
  "goal:goalDock"                # goal 面板
  "fork:iconAction"              # fork 入口（图标动作行）
  "attach:attRail"               # 附件面（草稿预览轨道）
  "slash:slashMenu"              # 斜杠命令菜单
)
# 12 个 roster namespace 面（附录 §11.4，裁决⑦全量）
ROSTER_FACES=(
  "terminal:termRoot"
  "terminalDock:dkStrip"
  "jobs:jobMenu"
  "scheduleCatalog:schedMenu"
  "scheduleManager:viewSchedule"
  "scheduleHistory:deliveryHistory"
  "scheduleCard:schedCreateCard"
  "subagents:subagentComposer"
  "deliverables:presentedCard"
  "deliverablesChanges:changedFilesCard"
  "workspaceFiles:filesBody"
  "settings:viewSettings"
  "pluginManager:invCard"
  "messageFeedback:fbAction"
  "sessionReference:refMenu"
)

fail=0
check() {
  local name="$1" needle="$2"
  if grep -q "$needle" "$WORK_DIR/dom.html"; then
    echo "PASS  $name"
  else
    echo "FAIL  $name ($needle missing)" >&2
    fail=1
  fi
}

echo "== 五面（W1-e 前置）"
for entry in "${FIVE_FACES[@]}"; do check "${entry%%:*}" "${entry#*:}"; done
echo "== roster 面（裁决⑦全量）"
for entry in "${ROSTER_FACES[@]}"; do check "${entry%%:*}" "${entry#*:}"; done

if [[ "$fail" -ne 0 ]]; then
  echo "probe: FAILED" >&2
  exit 1
fi
echo "probe: all sample faces visible"
