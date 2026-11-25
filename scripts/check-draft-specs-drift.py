#!/usr/bin/env python3
"""draft-specs 再生漂移闸：`agent-spec requirements draft-specs` 是全量再生（无
作用域参数，--help 实证），本脚本在 scratch 目录再生并把再生草稿与在仓 spec
逐文件比对，防止机械再生把已实现切片的合约改坏。

背景（2026-11-25 实证两次）：draft-specs 把每份知识文件重写为草稿——真实
Test 选择器回退 pending_*、手写 Decisions/Boundaries 收缩为模板行、文件名换成
知识文件 slug（在仓是 task-req-fr-web-w0-assembly 形短名）。第一次直接落盘把
23 份非 web 合约整段重写，靠逐份核实后 git restore 抢救；第二次（W3-a）复核
确认 16 份长名 web 草稿全部是冗余投影。故 draft-specs 的落盘必须经本闸点名。

语义（check-import-drift 判例同构，落盘面更严）：
  NEW    只在再生命中（satisfies 配对不到在仓）→ 本切片新草稿；未点名即红
  STALE  在仓 spec 配不到任何再生草稿（需求被拆走或 spec 落后）→ 红线
  DRIFT  配对成功但正文不同 → 信息性清单（整体落盘会重写它们）；落盘必须
         --land 逐份点名，且只能点名 --allow-new / --expect-drift 声明过的文件

配对规则：再生草稿文件名是知识文件 slug（会漂移），按 frontmatter `satisfies:`
集合做子集配对（在仓一份 spec 可 satisfy 多个 REQ——W1-c gateway 判例——再生
按单 REQ 投影两份草稿，两者都配到同一份在仓文件）。判定基准=HEAD 的在仓文件
（工作区对已跟踪 spec 的未提交手修视为有意修订）；正文比较剔除 `stamp:` 段
（验证历史记录，随归档变化，与 import 闸剔除 status 行同理）。

用法：
  python3 scripts/check-draft-specs-drift.py --allow-new <新草稿文件名>
        # 本切片标准流：新草稿点名后放行；其余一切只读
  python3 scripts/check-draft-specs-drift.py --land <文件名> --allow-new <同>
        # 检查干净后把点名的草稿拷入 specs/generated（只拷点名文件）
"""
from __future__ import annotations

import argparse
import importlib.util
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SPECS = ROOT / "specs" / "generated"


def run_draft_specs(target: Path) -> None:
    """Regenerate drafts into `target`, then apply the same refinement the
    landing sequence runs (CLAUDE.md: draft-specs -> refine-drafts). Without
    the refinement pass every comparison would report phantom drift: the raw
    drafts lack the shared Forbidden block refine-drafts appends."""
    subprocess.run(
        [
            "agent-spec",
            "requirements",
            "draft-specs",
            "--knowledge",
            str(ROOT / "knowledge"),
            "--out",
            str(target),
        ],
        check=True,
        cwd=ROOT,
        stdout=subprocess.DEVNULL,
    )
    script = ROOT / "scripts" / "refine-drafts.py"
    spec_obj = importlib.util.spec_from_file_location("fr_refine_drafts", script)
    module = importlib.util.module_from_spec(spec_obj)
    spec_obj.loader.exec_module(module)
    for path in sorted(target.glob("*.spec.md")):
        module.refine(path)


def head_text(rel: str) -> str | None:
    result = subprocess.run(
        ["git", "show", f"HEAD:{rel}"],
        cwd=ROOT,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
    )
    return result.stdout.decode("utf-8") if result.returncode == 0 else None


def frontmatter(text: str) -> str:
    """The spec frontmatter = everything before the first blank line."""
    return text.split("\n\n", 1)[0]


def body(text: str) -> str:
    parts = text.split("\n\n", 1)
    return parts[1] if len(parts) == 2 else ""


def satisfies_set(text: str) -> frozenset[str]:
    for line in text.splitlines():
        if line.startswith("satisfies:"):
            inner = line[len("satisfies:") :].strip().strip("[]")
            return frozenset(item.strip() for item in inner.split(",") if item.strip())
    return frozenset()


def comparable(text: str) -> str:
    """Strip the `stamp:` trailer (verification history; expected to differ)."""
    lines = []
    skipping = False
    for line in text.splitlines():
        if line.startswith("stamp:"):
            skipping = True
            continue
        if skipping and (line.startswith(" ") or not line.strip()):
            continue
        skipping = False
        lines.append(line)
    return "\n".join(lines)


def pairing_candidates(
    live_by_satisfies: dict[frozenset[str], list[str]], regen_key: frozenset[str]
) -> list[str]:
    """In-tree specs whose `satisfies` set contains the draft's (subset rule).

    A regeneration project is always a whole-requirement draft, so its
    `satisfies` list is the requirement ids it was generated from; an in-tree
    slice may cover those plus more (the W1-c gateway spec satisfies both the
    gateway and the remote-access requirement while the regeneration projects
    two separate drafts). Superset matching pairs both projections to the one
    in-tree file instead of reporting phantom NEW/STALE rows.
    """
    return [
        name
        for key, names in live_by_satisfies.items()
        if regen_key <= key
        for name in names
    ]


def main() -> int:
    parser = argparse.ArgumentParser(description="Check draft-specs regeneration drift.")
    parser.add_argument(
        "--allow-new",
        action="append",
        default=[],
        metavar="FILE",
        help="Regenerated draft file name this slice may add (repeatable).",
    )
    parser.add_argument(
        "--expect-drift",
        action="append",
        default=[],
        metavar="FILE",
        help="In-tree spec allowed to be rewritten when landing (repeatable).",
    )
    parser.add_argument(
        "--expect-stale",
        action="append",
        default=[],
        metavar="FILE",
        help="In-tree spec allowed to have no regeneration pairing (repeatable).",
    )
    parser.add_argument(
        "--land",
        action="append",
        default=[],
        metavar="FILE",
        help="After a clean check, copy this regenerated draft into specs/generated (repeatable).",
    )
    args = parser.parse_args()

    # A throwaway directory is the point: nothing lands until the named set
    # passes, so a failing gate can never poison the tree.
    scratch = Path(tempfile.mkdtemp(prefix="fr-draft-specs-drift."))
    try:
        run_draft_specs(scratch)
        regen = {p.name: p.read_text(encoding="utf-8") for p in scratch.glob("*.md")}
    finally:
        shutil.rmtree(scratch, ignore_errors=True)

    live: dict[str, str] = {}
    for path in sorted(SPECS.glob("*.spec.md")):
        rel = path.relative_to(ROOT).as_posix()
        if (head := head_text(rel)) is not None:
            live[path.name] = head
        else:
            live[path.name] = path.read_text(encoding="utf-8")

    live_by_satisfies: dict[frozenset[str], list[str]] = {}
    for name, text in live.items():
        live_by_satisfies.setdefault(satisfies_set(frontmatter(text)), []).append(name)

    new: list[str] = []
    drift: list[str] = []
    unchanged: list[str] = []
    for name, regen_text in sorted(regen.items()):
        candidates = pairing_candidates(live_by_satisfies, satisfies_set(frontmatter(regen_text)))
        if not candidates:
            new.append(name)
        elif any(
            comparable(body(live[target])) == comparable(body(regen_text))
            for target in candidates
        ):
            unchanged.append(name)
        else:
            drift.append(name)

    paired: set[str] = set()
    for regen_text in regen.values():
        paired.update(pairing_candidates(live_by_satisfies, satisfies_set(frontmatter(regen_text))))
    stale = sorted(name for name in live if name not in paired)

    sys.stdout.write(
        f"draft-specs drift check: {len(regen)} regenerated, {len(live)} in tree\n"
        f"  unchanged : {len(unchanged)}\n"
        f"  NEW       : {len(new)}" + (f" -> {', '.join(new)}" if new else "") + "\n"
        f"  DRIFT     : {len(drift)}（整体落盘会重写；--land 逐份点名）\n"
        f"  STALE     : {len(stale)}\n"
    )
    for title, flag, names in (
        ("NEW — 再生写了在仓没有的草稿（只允许 --allow-new 点名的新增）", None, new),
        ("STALE — 在仓 spec 配不到再生草稿（需求被拆走或 spec 落后）", None, stale),
        ("DRIFT — 配对成功但正文不同（落盘须 --land 且须先声明）", None, drift),
    ):
        if names:
            sys.stderr.write(f"\n{title}：\n")
            for name in names:
                sys.stderr.write(f"  {name}\n")

    allow_new = set(args.allow_new)
    expect_drift = set(args.expect_drift)
    expect_stale = set(args.expect_stale)
    undeclared_new = [name for name in new if name not in allow_new]
    undeclared_stale = [name for name in stale if name not in expect_stale]
    undeclared_naming = [name for name in allow_new if name not in set(new)]
    undeclared_naming += [name for name in expect_drift if name not in set(drift) | set(new)]
    undeclared_naming += [name for name in expect_stale if name not in set(stale)]

    failed = bool(undeclared_new or undeclared_stale or undeclared_naming)
    for title, names in (
        ("NEW 未点名（本切片新草稿必须 --allow-new 声明）", undeclared_new),
        ("STALE 未点名（在仓 spec 失去配对必须 --expect-stale 声明）", undeclared_stale),
        ("点名了并未发生的文件（拼错或修订未生效）", undeclared_naming),
    ):
        if names:
            sys.stderr.write(f"\n{title}：\n")
            for name in names:
                sys.stderr.write(f"  {name}\n")

    if failed:
        sys.stderr.write(
            "\n裁决方向：新草稿走 --allow-new；需求拆走/落后走 --expect-stale；"
            "DRIFT 文件一律不落盘（以在仓为准）。禁止把再生草稿整体拷入覆盖手写合约。\n"
        )
        return 1

    if args.land:
        landable = allow_new | expect_drift
        refused = [name for name in args.land if name not in landable]
        missing = [name for name in args.land if name not in set(regen)]
        if refused or missing:
            for title, names in (
                ("--land 拒绝（未先经 --allow-new/--expect-drift 声明）", refused),
                ("--land 文件不在再生输出中", missing),
            ):
                if names:
                    sys.stderr.write(f"\n{title}：\n")
                    for name in names:
                        sys.stderr.write(f"  {name}\n")
            return 1
        scratch = Path(tempfile.mkdtemp(prefix="fr-draft-specs-land."))
        try:
            run_draft_specs(scratch)
            for name in args.land:
                shutil.copy2(scratch / name, SPECS / name)
        finally:
            shutil.rmtree(scratch, ignore_errors=True)
        sys.stdout.write(f"\nlanded {len(args.land)} file(s): {', '.join(args.land)}\n")
        return 0

    sys.stdout.write("\nclean.\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
