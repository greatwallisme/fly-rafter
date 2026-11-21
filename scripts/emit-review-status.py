#!/usr/bin/env python3
"""Emit the per-document 修复状态 section for the review docs.

Source of truth: audit.json (the Phase 0 inventory) joined to the LEDGER
map in scripts/verify-remediation-ledger.py (the Phase 19 second pass);
REFUTED_NOTES / PHASE19_ITEMS carry the rulings the ledger cannot express.
The section is idempotent: re-running replaces the block between its markers.

Run: python3 scripts/emit-review-status.py [--check]
--check exits 1 when a document's section is missing or stale.
"""
import importlib.util
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
AUDIT = ROOT / ".planning/2026-11-19-review-leftover-remediation/audit.json"
START = "<!-- review-status:start -->"
END = "<!-- review-status:end -->"

REFUTED_NOTES = {
    ("shell", "P2-1"): "证伪（2026-11-20 用户裁定）：dsh `disposeAll` 置 `disposing` 且永不复位，re-activation 走新 registry + 新 setup，故「服务在但无 backend」不可观察",
    ("lsp", "P2-9"): "保持现状（2026-11-20 裁定）：ABI 回复是极小的 `{\"activation\":N}`，固定 64 字节缓冲在协议上不可能溢出",
    ("lsp", "Nit-35"): "半修（Phase 14）：扫描半边改 `scan_from` 游标；`drain(..body_end)` 保留，帧连续消费时总搬移量等于剩余字节数，无行为可测",
    ("mcp", "P1-24"): "证伪（Phase 15）：dsh `tools.ts:261-263` 同样单 text 块、忽略 args、structuredContent 留在 canonical value，fr 逐字对应",
    ("mcp", "P2-29"): "证伪（Phase 15）：dsh `connection.ts:320-333` 超限同样落 catch → scheduleReconnect 退避重试，为 1:1 保留",
}

PHASE19_ITEMS = {
    ("permissions-sandbox", "P1-3"): (
        "Phase 19 补修（分片时漏入）：`sync_channel(64)` + `try_send` 满道 fail-closed、"
        "teardown 2s 预算轮询 `is_finished` 超时弃线+诊断、失败经 `PinFailures` 计数并在 teardown 汇总",
        ["a_full_pin_lane_refuses_the_seed_rather_than_parking",
         "a_pin_failure_lands_in_the_teardown_record",
         "teardown_abandons_a_wedged_pin_worker_within_the_budget"],
    ),
}


def load_ledger():
    spec = importlib.util.spec_from_file_location(
        "ledger", ROOT / "scripts/verify-remediation-ledger.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def render_doc(doc, entries, ledger):
    lines = [START, "", "## 本轮修复状态（2026-11-21，review-leftover-remediation Phase 19 收口核对）", ""]
    unfixed = [e for e in entries if e["status"] == "unfixed"]
    fixed_before = sum(1 for e in entries if e["status"] == "fixed")
    rejected = sum(1 for e in entries if e["status"] == "rejected")
    if not unfixed:
        lines.append(
            f"本轮无未修项：{fixed_before} 条在 Phase 0 盘点前已修，{rejected} 条经审核自驳不进清单。")
    else:
        lines.append(
            f"{len(unfixed)} 条未修项全部处置完毕（Phase 0 盘点前已有 {fixed_before} 条修完、"
            f"{rejected} 条自驳不进清单）。")
    lines.append("")
    if unfixed:
        lines.append("| 条目 | 处置 | 钉测 / 证据 |")
        lines.append("| --- | --- | --- |")
    for entry in unfixed:
        eid = entry["id"].rsplit(" ", 1)[-1]
        title = entry["title"]
        key = (doc, eid)
        if key in PHASE19_ITEMS:
            how, tests = PHASE19_ITEMS[key]
            dest = f"**已修（{how}）**"
            evidence = "、".join(f"`{t}`" for t in tests)
        elif key in REFUTED_NOTES:
            dest = f"**不修 —— {REFUTED_NOTES[key]}**"
            evidence = "就地标注"
        else:
            slot = ledger.LEDGER.get(doc, {}).get(eid)
            if slot is None:
                dest = "**未归类（需人工核对）**"
                evidence = "—"
            else:
                phase, disposition, tests = slot
                if disposition == "refuted":
                    dest = f"**不修（Phase {phase} 裁定，见 findings.md）**"
                    evidence = "就地标注"
                else:
                    dest = f"已修（Phase {phase}）"
                    evidence = "、".join(f"`{t}`" for t in tests) if tests else "结构性/文档类修复（无行为钉测）"
        lines.append(f"| {eid} {title} | {dest} | {evidence} |")
    lines.append("")
    lines.append(END)
    return "\n".join(lines)


def main() -> int:
    check = "--check" in sys.argv[1:]
    ledger = load_ledger()
    audit = json.loads(AUDIT.read_text())
    by_doc: dict[str, list] = {}
    for entry in audit:
        by_doc.setdefault(entry["doc"], []).append(entry)

    drift = []
    for doc, entries in sorted(by_doc.items()):
        path = ROOT / "doc/review" / f"{doc}.md"
        if not path.exists():
            drift.append(f"missing review doc: {path}")
            continue
        text = path.read_text()
        section = render_doc(doc, entries, ledger)
        if START in text and END in text:
            pattern = re.compile(re.escape(START) + r".*?" + re.escape(END), re.S)
            updated = pattern.sub(section, text)
        else:
            updated = text.rstrip("\n") + "\n\n" + section + "\n"
        if updated != text:
            if check:
                drift.append(f"stale review status: {path}")
            else:
                path.write_text(updated)
    if check:
        for line in drift:
            sys.stdout.write(line + "\n")
        return 1 if drift else 0
    sys.stdout.write(f"review status sections written for {len(by_doc)} documents\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
