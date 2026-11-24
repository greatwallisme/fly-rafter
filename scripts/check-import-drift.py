#!/usr/bin/env python3
"""import 漂移闸：`agent-spec requirements import` 是全量再生，本脚本在落盘前把
「再生的知识库」与「在仓知识库」逐文件比对，防止机械 import 把手工维护的内容改坏。

背景（2026-11-23 实证）：import 会重写 knowledge/requirements 下每一个文件。历史上
两次直接落盘都带入了与本次变更无关的内容漂移——
  - intake 被手改成 `session/list`（wire 形）却用在方法清单里，再生后与附录 §11.3
    的 `session.list` 矛盾；
  - 手工补条款时漏掉生成器在 Requirements 与 Scenarios 之间的规范空行。
两者都属于「驴头不对马嘴」：文本还在，语义已错。故 import 不再直接落盘，先跑本闸。

用法：
  python3 scripts/check-import-drift.py                     # 只检查，有意外漂移即非零退出
  python3 scripts/check-import-drift.py --apply             # 检查通过后落盘并打印需 transition 的 id
  python3 scripts/check-import-drift.py --expect-drift F --apply
        # 有意修订该需求时显式点名唯一允许漂移的文件；未点名的漂移仍失败

分类（`status:` 行按 import 语义恒变 accepted→proposed，故从比较中剔除）：
  DRIFT  两处都有但正文不同 → 真漂移，需人工裁决方向（默认失败）
  NEW    只在再生命中 → 新增需求块（期望：本切片新增的那一个）
  STALE  只在在仓副本中 → 需求块被删或文件落后（README/模板除外），失败
"""
from __future__ import annotations

import argparse
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
INTAKE = ROOT / "doc" / "requirements-intake.md"
KNOWLEDGE = ROOT / "knowledge" / "requirements"

# import 不生成、也不应被 STALE 判据覆盖的非需求文件。
NON_REQUIREMENT = {"README.md", "req-template.md"}

STATUS_RE = re.compile(r"^status: .*$", re.MULTILINE)
ID_RE = re.compile(r"^id: (\S+)$", re.MULTILINE)


def without_status(text: str) -> str:
    """Drop the governance status line; import always resets it to `proposed`."""
    return STATUS_RE.sub("", text)


def import_into(target: Path) -> None:
    subprocess.run(
        [
            "agent-spec",
            "requirements",
            "import",
            "--from",
            str(INTAKE),
            "--out",
            str(target),
        ],
        check=True,
        cwd=ROOT,
        stdout=subprocess.DEVNULL,
    )


def requirement_id(text: str) -> str | None:
    match = ID_RE.search(text)
    return match.group(1) if match else None


def report_drift(drift: list[str], live_files: dict[str, Path], regen_files: dict[str, Path]) -> None:
    sys.stderr.write("\nDRIFT — 再生输出与在仓正文不同（手工维护的内容会被 import 改掉）：\n")
    for name in drift:
        sys.stderr.write(f"\n--- {name}\n")
        subprocess.run(
            [
                "diff",
                "-u",
                "--label",
                f"knowledge/requirements/{name}",
                "--label",
                f"regenerated/{name}",
                str(live_files[name]),
                str(regen_files[name]),
            ],
            cwd=ROOT,
        )
    sys.stderr.write(
        "\n裁决方向：改 intake 使其成为真源，或改知识文件使预期成立；"
        "禁止直接把错误的一方 import 过去。\n"
    )


def main() -> int:
    parser = argparse.ArgumentParser(description="Check requirements import drift.")
    parser.add_argument(
        "--apply",
        action="store_true",
        help="Land the regenerated files after a clean check and print ids to re-accept.",
    )
    parser.add_argument(
        "--expect-drift",
        action="append",
        default=[],
        metavar="FILE",
        help="Requirement file name whose body drift is intentional (repeatable).",
    )
    args = parser.parse_args()

    if not INTAKE.is_file():
        sys.stderr.write(f"missing intake: {INTAKE}\n")
        return 2

    with tempfile.TemporaryDirectory(prefix="fr-import-drift.") as tmp:
        regenerated = Path(tmp)
        import_into(regenerated)

        regen_files = {p.name: p for p in regenerated.glob("*.md")}
        live_files = {p.name: p for p in KNOWLEDGE.glob("*.md")}

        drift: list[str] = []
        new: list[str] = []
        unchanged: list[str] = []
        for name, regen_path in sorted(regen_files.items()):
            live_path = live_files.get(name)
            if live_path is None:
                new.append(name)
            elif without_status(live_path.read_text(encoding="utf-8")) == without_status(
                regen_path.read_text(encoding="utf-8")
            ):
                unchanged.append(name)
            else:
                drift.append(name)

        stale = sorted(
            name
            for name in live_files
            if name not in regen_files and name not in NON_REQUIREMENT
        )

        sys.stdout.write(
            f"import drift check: {len(regen_files)} regenerated, "
            f"{len(live_files)} in tree\n"
            f"  unchanged : {len(unchanged)}\n"
            f"  NEW       : {len(new)}" + (f" -> {', '.join(new)}" if new else "") + "\n"
        )
        if drift:
            sys.stdout.write(f"  DRIFT     : {len(drift)}\n")
        if stale:
            sys.stdout.write(f"  STALE     : {len(stale)}\n")

        unexpected = [name for name in drift if name not in set(args.expect_drift)]
        undeclared = [name for name in args.expect_drift if name not in set(drift)]
        if undeclared:
            sys.stderr.write(
                "\n--expect-drift 点名了并不漂移的文件（修订未生效或文件名拼错）：\n"
            )
            for name in undeclared:
                sys.stderr.write(f"  {name}\n")

        if unexpected:
            report_drift(unexpected, live_files, regen_files)
        if stale:
            sys.stderr.write("\nSTALE — 在仓存在但再生命中缺席（需求块被删或文件落后）：\n")
            for name in stale:
                sys.stderr.write(f"  {name}\n")

        if unexpected or stale or undeclared:
            return 1

        if not args.apply:
            declared = len(args.expect_drift)
            sys.stdout.write(
                f"\nclean ({declared} declared body revision(s); no undeclared drift).\n"
            )
            return 0

        # 漂移已按点名放行：新增、仅 status 归位、有意修订三者一并落盘后统一 transition。
        landed = sorted(set(new) | set(unchanged) | set(drift))
        for name in landed:
            shutil.copy2(regen_files[name], KNOWLEDGE / name)

        ids = [
            req_id
            for name in landed
            if (req_id := requirement_id((KNOWLEDGE / name).read_text(encoding="utf-8")))
        ]
        sys.stdout.write(f"\napplied {len(landed)} file(s); re-accept {len(ids)} id(s):\n")
        sys.stdout.write(" ".join(ids) + "\n")
        return 0


if __name__ == "__main__":
    sys.exit(main())
