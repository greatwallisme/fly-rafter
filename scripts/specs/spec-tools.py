#!/usr/bin/env python3
"""Specification maintenance tools for Fly Rafter.

Usage: python3 scripts/specs/spec-tools.py <command> [args...]
Commands: import-drift, draft-specs-drift, refine-drafts,
bind-config, bind-prompt, bind-session, bind-tui.
"""

from __future__ import annotations

import os
import re
import sys
from pathlib import Path

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
_REPO_ROOT = Path(REPO_ROOT)

_REFINE_BOUNDARIES: dict[str, list[str]] = {
    "REQ-FR-CONFIG": ["crates/fr-config/**", "crates/fr-schema/**", "crates/fr/**"],
    # 2026-11-14 36f F2 credentials-local 全量：fr-credentials rlib + 插件 +
    # wire 常量 + rail + 三 provider 解析接线 + tui bundle 行 + 宿主注入。
    "REQ-FR-CREDENTIALS": [
        "crates/fr-credentials/**",
        "crates/fr-credentials-local/**",
        "crates/fr-wire/src/services.rs",
        "crates/fr-schema/**",
        "crates/fr-llm-deepseek/**",
        "crates/fr-llm-openai/**",
        "crates/fr-llm-anthropic/**",
        "crates/fr-config/src/bundles/tui/**",
        "crates/fr/**",
        "Cargo.toml",
        "Cargo.lock",
    ],
    # 2026-11-12 决策 51 拆激活：REQ-FR-SESSION-23 行为面测试随投影注册表迁
    # fr-session-projections（选择器保名），行为合约边界随之含两 crate。
    "REQ-FR-SESSION": ["crates/fr-session/**", "crates/fr-session-projections/**"],
    # 2026-11-12 决策 51 拆激活（Phase 30 环族清剿）：拆分面=新工件+sp 瘦身+
    # fr-wire 归属注释+四 bundle 装配行+宿主 boot/scope 测试。
    "REQ-FR-SESSION-PROJECTIONS": [
        "crates/fr-session-projections/**",
        "crates/fr-session/**",
        "crates/fr-wire/**",
        "crates/fr-config/**",
        "crates/fr/**",
    ],
    "REQ-FR-AGENT-LOOP": ["crates/fr-agent-loop/**"],
    "REQ-FR-TOOLS": [
        "crates/fr-tools/**",
        "crates/fr-guard-repeat-reminder/**",
        "crates/fr-guard-timeout/**",
        # 2026-10-29 Q-A 裁决：调度语义（exclusive 屏障/有界池/惰性重分类/
        # concludeTurn 门控）实现在 fr-agent-loop/driver.rs，测试落点同侧。
        "crates/fr-agent-loop/**",
    ],
    "REQ-FR-PTC": ["crates/fr-ptc/**"],
    "REQ-FR-PROMPT": ["crates/fr-system-prompt/**"],
    "REQ-FR-APPROVAL": ["crates/fr-approval/**"],
    "REQ-FR-SANDBOX": ["crates/fr-sandbox/**"],
    # 2026-11-02 裁决 1：度量归属=独立插件 fr-token-meter（PRD 4.5 行+
    # 19.2 条 37），压缩消费其 token-meter 服务缝——交付面含两 crate。
    "REQ-FR-COMPACTION": [
        "crates/fr-compaction/**",
        "crates/fr-token-meter/**",
    ],
    "REQ-FR-LLM": [
        "crates/fr-llm/**",
        "crates/fr-llm-deepseek/**",
        "crates/fr-llm-openai/**",
        "crates/fr-llm-anthropic/**",
    ],
    "REQ-FR-MCP": ["crates/fr-mcp/**"],
    "REQ-FR-SUBAGENT": ["crates/fr-subagent/**", "crates/fr-subagent-acp/**"],
    "REQ-FR-COMMANDS": ["crates/fr-commands/**"],
    "REQ-FR-BUILTIN-TOOLS": ["crates/fr-tools-builtin/**"],
    "REQ-FR-HEADLESS": ["crates/fr-headless/**"],
    "REQ-FR-TUI": ["crates/fr-tui/**"],
    "REQ-FR-ACP": ["crates/fr-acp/**"],
    "REQ-FR-SDK": ["crates/fr-sdk/**"],
    "REQ-FR-HOOKS": [
        "crates/fr-hook-protocol/**",
        "crates/fr-hooks-claude-code/**",
        "crates/fr-hooks-codex/**",
        "crates/fr-wire/src/services.rs",
        "crates/fr-schema/**",
        "crates/fr-agent-loop/**",
        "crates/fr/tests/**",
        "Cargo.toml",
        "Cargo.lock",
        "scripts/**",
        "doc/**",
    ],
    "REQ-FR-WEBHOOK": [
        "crates/fr-webhook/**",
        "crates/fr-webhook-github/**",
        "crates/fr-wire/src/services.rs",
        "crates/fr-schema/**",
        "crates/fr-web/**",
        "crates/fr-permission-presets/**",
        "crates/fr-workspace/**",
        "crates/fr/tests/**",
        "Cargo.toml",
        "Cargo.lock",
        "scripts/**",
        "doc/**",
    ],
    "REQ-FR-SSH": [
        "crates/fr-ssh/**",
        "crates/fr-ssh-helper-runtime/**",
        "crates/fr-fs-ssh/**",
        "crates/fr-subprocess-ssh/**",
        "crates/fr-sandbox-ssh/**",
        "crates/fr-shell/**",
        "crates/fr-tools-builtin/**",
        "crates/fr-sandbox/**",
        "crates/fr-wire/src/services.rs",
        "crates/fr-schema/**",
        "crates/fr/tests/**",
        "Cargo.toml",
        "Cargo.lock",
        "scripts/**",
        "doc/**",
    ],
    "REQ-FR-WORKFLOW": [
        "crates/fr-workflow/**",
        "crates/fr-workflow-ptc/**",
        "crates/fr-tool-workflow/**",
        "crates/fr-ptc/**",
        "crates/fr-subagent/**",
        "crates/fr-shell/**",
        "crates/fr-wire/src/services.rs",
        "crates/fr-schema/**",
        "crates/fr-config/**",
        "crates/fr-agent-preset/**",
        "crates/fr/tests/**",
        "Cargo.toml",
        "Cargo.lock",
        "scripts/**",
        "doc/**",
    ],
    "REQ-FR-QUALITY": ["crates/**", "Cargo.toml", "rust-toolchain.toml"],
    "REQ-FR-SCOPE": ["crates/**", "doc/**"],
}

_REFINE_SHARED_FORBIDDEN = [
    "任何领域 crate 不得依赖入口 crate（fr-headless/fr-tui/fr-acp/fr-sdk）",
    "不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过",
    "不得引入 PRD 19.1 排除清单条目",
]


def _refine_satisfies_id(text: str) -> str | None:
    m = re.search(r"^satisfies: \[(REQ-FR-[A-Z-]+)\]", text, re.M)
    return m.group(1) if m else None


def refine_draft_file(path: Path) -> bool:
    text = path.read_text()
    original = text
    req = _refine_satisfies_id(text)
    if req is None:
        return False

    # 1. 悬空 depends 行
    text = re.sub(r"^depends: \[REQ-FR-[^\n]*\n", "", text, flags=re.M)

    # 2. Allowed Changes 替换
    globs = _REFINE_BOUNDARIES.get(req)
    if globs:
        allowed_block = "### Allowed Changes\n" + "".join(f"- {g}\n" for g in globs)
        text = re.sub(
            r"### Allowed Changes\n(?:- .*\n)+", allowed_block, text, count=1
        )

    # 3. 共享 Forbidden 追加（去重）
    m = re.search(r"(### Forbidden\n(?:- .*\n)+)", text)
    if m:
        block = m.group(1)
        add = "".join(f"- {f}\n" for f in _REFINE_SHARED_FORBIDDEN if f not in block)
        text = text.replace(block, block + add, 1)

    if text != original:
        path.write_text(text)
        return True
    return False


def _cmd_refine_drafts(argv):
    """Refine all generated spec drafts in place."""
    import sys
    _saved_argv = sys.argv
    sys.argv = [sys.argv[0], *argv]
    try:
        specs = _REPO_ROOT / "specs" / "generated"
        if not specs.is_dir():
            print(f"missing {specs}", file=sys.stderr)
            return 1
        changed = sum(1 for path in sorted(specs.glob("*.spec.md")) if refine_draft_file(path))
        print(f"refined {changed} specs under {specs}")
        return 0
    finally:
        sys.argv = _saved_argv

def _cmd_import_drift(argv):
    """Check requirements intake regeneration drift."""
    import sys
    _saved_argv = sys.argv
    sys.argv = [sys.argv[0], *argv]
    try:
        """import 漂移闸：`agent-spec requirements import` 是全量再生，本脚本在落盘前把
        「再生的知识库」与「在仓知识库」逐文件比对，防止机械 import 把手工维护的内容改坏。

        背景（2026-11-23 实证）：import 会重写 knowledge/requirements 下每一个文件。历史上
        两次直接落盘都带入了与本次变更无关的内容漂移——
          - intake 被手改成 `session/list`（wire 形）却用在方法清单里，再生后与附录 §11.3
            的 `session.list` 矛盾；
          - 手工补条款时漏掉生成器在 Requirements 与 Scenarios 之间的规范空行。
        两者都属于「驴头不对马嘴」：文本还在，语义已错。故 import 不再直接落盘，先跑本闸。

        用法：
          python3 scripts/specs/spec-tools.py import-drift                     # 只检查，有意外漂移即非零退出
          python3 scripts/specs/spec-tools.py import-drift --apply             # 检查通过后落盘并打印需 transition 的 id
          python3 scripts/specs/spec-tools.py import-drift --expect-drift F --apply
                # 有意修订该需求时显式点名唯一允许漂移的文件；未点名的漂移仍失败

        分类（`status:` 行按 import 语义恒变 accepted→proposed，故从比较中剔除）：
          DRIFT  两处都有但正文不同 → 真漂移，需人工裁决方向（默认失败）
          NEW    只在再生命中 → 新增需求块（期望：本切片新增的那一个）
          STALE  只在在仓副本中 → 需求块被删或文件落后（README/模板除外），失败
        """

        import argparse
        import re
        import shutil
        import subprocess
        import sys
        import tempfile
        from pathlib import Path

        ROOT = _REPO_ROOT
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
        return main()
    finally:
        sys.argv = _saved_argv

def _cmd_draft_specs_drift(argv):
    """Check draft-specs regeneration drift."""
    import sys
    _saved_argv = sys.argv
    sys.argv = [sys.argv[0], *argv]
    try:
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
          python3 scripts/specs/spec-tools.py draft-specs-drift --allow-new <新草稿文件名>
                # 本切片标准流：新草稿点名后放行；其余一切只读
          python3 scripts/specs/spec-tools.py draft-specs-drift --land <文件名> --allow-new <同>
                # 检查干净后把点名的草稿拷入 specs/generated（只拷点名文件）
        """

        import argparse
        import importlib.util
        import shutil
        import subprocess
        import sys
        import tempfile
        from pathlib import Path

        ROOT = _REPO_ROOT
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
            for path in sorted(target.glob("*.spec.md")):
                refine_draft_file(path)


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
        return main()
    finally:
        sys.argv = _saved_argv

def _cmd_bind_config(argv):
    """Bind config task-contract scenarios to test selectors."""
    import sys
    _saved_argv = sys.argv
    sys.argv = [sys.argv[0], *argv]
    try:
        """Bind implemented fr-config scenarios in the CONFIG task contract to real
        cargo test selectors (Q15A, 2026-10-22 user ruling).

        Binding discipline (doc/binding-audit.md section 7 — binding every selector
        through this script means accepting all eight rules):

        1. One test bound to several scenarios must assert every clause of each
           scenario's Then; partial coverage stays pending.
        2. Every input the scenario Given names must appear in the test fixtures —
           no "equivalent" stand-ins.
        3. Comments claiming assertions never count; the audit judges code asserts.
        4. No println / zero-assert probes in any commit.
        5. Before committing, diff the per-file `#[test]` list against this map;
           names and counts must match.
        6. Mappings above two scenarios need a verification entry in the audit book
           first.
        7. A Then half-covered by a module that does not exist yet never binds (no
           premature bindings).
        8. A Then conflicting with dsh truth goes to contract-errata ruling first;
           never bind the implementation side.

        Idempotent: each pair asserts the current selector before replacing, so
        re-running after `draft-specs` regeneration re-applies the binding map.
        Scenarios whose behavior has no proving test yet are deliberately left
        pending_* (never bind a selector that does not assert the scenario's Then).
        """

        from pathlib import Path

        SPEC = Path("specs/generated/task-req-fr-config-requirement.spec.md")

        # (scenario title, expected current selector prefix, new selector)
        PAIRS = [
            ("config dsh-lsp-stdio servers 默认", "pending_req_fr_config", "lsp_stdio_rail_pins_the_servers"),
            ("config dsh-lsp-stdio servers 约束", "pending_req_fr_config", "lsp_stdio_rail_pins_the_servers"),
            ("config dsh-tool-lsp maxLocations 默认", "pending_req_fr_config", "tool_lsp_config_pins_the_caps"),
            ("config dsh-tool-lsp maxLocations 约束", "pending_req_fr_config", "tool_lsp_config_pins_the_caps"),
            ("config dsh-tool-lsp maxResultChars 默认", "pending_req_fr_config", "tool_lsp_config_pins_the_caps"),
            ("config dsh-tool-lsp maxResultChars 约束", "pending_req_fr_config", "tool_lsp_config_pins_the_caps"),
            ("config dsh-tool-lsp timeoutMs 默认", "pending_req_fr_config", "tool_lsp_config_pins_the_caps"),
            ("config dsh-tool-lsp timeoutMs 约束", "pending_req_fr_config", "tool_lsp_config_pins_the_caps"),
            ("默认值 web searchProvider", "pending_req_fr_config", "baked_composition_pins_the_base_patch"),
            ("默认值 web fetchProvider", "pending_req_fr_config", "baked_composition_pins_the_base_patch"),
            ("默认值 tool-web searchTimeoutMs", "pending_req_fr_config", "baked_composition_pins_the_base_patch"),
            ("config dsh-tool-web search 默认", "pending_req_fr_config", "builtin_config_pins_web_groups"),
            ("config dsh-tool-web search 约束", "pending_req_fr_config", "builtin_config_pins_web_groups"),
            ("config dsh-tool-web fetch 默认", "pending_req_fr_config", "builtin_config_pins_web_groups"),
            ("config dsh-tool-web fetch 约束", "pending_req_fr_config", "builtin_config_pins_web_groups"),
            ("config dsh-tool-web fetchTimeoutMs 默认", "pending_req_fr_config", "builtin_config_pins_web_groups"),
            ("config dsh-tool-web fetchTimeoutMs 约束", "pending_req_fr_config", "builtin_config_pins_web_groups"),
            ("config dsh-tool-web searchTimeoutMs 默认", "pending_req_fr_config", "builtin_config_pins_web_groups"),
            ("config dsh-tool-web searchTimeoutMs 约束", "pending_req_fr_config", "builtin_config_pins_web_groups"),
            ("config dsh-tool-web fetchMaxOutputChars 默认", "pending_req_fr_config", "builtin_config_pins_web_groups"),
            ("config dsh-tool-web fetchMaxOutputChars 约束", "pending_req_fr_config", "builtin_config_pins_web_groups"),
            ("config dsh-web-deepseek-api / dsh-web-fetch-http count 默认", "pending_req_fr_config", "builtin_config_pins_web_groups"),
            ("config dsh-web-deepseek-api / dsh-web-fetch-http count 约束", "pending_req_fr_config", "builtin_config_pins_web_groups"),
            ("config dsh-web-deepseek-api / dsh-web-fetch-http sendOriginalQuestion 默认", "pending_req_fr_config", "builtin_config_pins_web_groups"),
            ("config dsh-web-deepseek-api / dsh-web-fetch-http sendOriginalQuestion 约束", "pending_req_fr_config", "builtin_config_pins_web_groups"),
            ("覆盖行仅翻转 disabled", "pending_req_fr_config", "toggle_only_override_keeps_other_keys"),
            ("覆盖行整键替换 config", "pending_req_fr_config", "config_override_replaces_wholesale"),
            ("覆盖行未命中 id 警告跳过", "pending_req_fr_config", "unmatched_and_mismatched_overrides_warn_and_skip"),
            ("覆盖行 name 不匹配警告跳过", "pending_req_fr_config", "unmatched_and_mismatched_overrides_warn_and_skip"),
            ("装配层次自底向上展开", "pending_req_fr_config", "stack_layers_ordered_bottom_up"),
            ("insert 行向根插入并保持首插序", "pending_req_fr_config", "insert_appends_and_later_layers_can_override"),
            ("profile 清单未知名 skipped 警告非致命", "pending_req_fr_config", "unknown_manifest_bundle_is_skipped_non_fatal"),
            ("profile 名校验拒绝非法名", "pending_req_fr_config", "invalid_profile_name_pins_dsh_text"),
            ("profile 模板首用自动初始化", "pending_req_fr_config", "fresh_headless_profile_auto_inits"),
            ("未知 profile 名报错", "pending_req_fr_config", "unknown_profile_pins_dsh_text"),
            ("profile 清单读失败与非对象文案逐字对齐", "pending_req_fr_config", "manifest_read_diagnostics_pins_dsh_texts"),
            ("可选 patch 缺文件为空层", "pending_req_fr_config", "optional_patch_absent_is_empty_layer"),
            ("--patch 缺文件报错", "pending_req_fr_config", "required_overlay_absent_fails_startup"),
            ("patch 解析错误 fail-closed", "pending_req_fr_config", "optional_patch_parse_error_is_fatal"),
            ("可选 patch 读失败文案逐字对齐", "pending_req_fr_config", "optional_patch_read_failure_pins_dsh_text"),
            ("--patch 读失败文案逐字对齐", "pending_req_fr_config", "overlay_read_failure_pins_dsh_text"),
            ("patch 文档形态错误文案逐字对齐", "pending_req_fr_config", "patch_document_shape_errors_pin_dsh_texts"),
            ("from-default-profile 缺 profile 拒绝装载", "pending_req_fr_config", "from_default_profile_without_profile_rejected"),
            ("编译产物为合法 loader 文档", "pending_req_fr_config", "compiled_document_is_valid_loader_config"),
            ("insert 行相对路径锚定到补丁文件目录", "pending_req_fr_config", "relative_insert_names_anchor_to_patch_dir"),
            ("覆盖行 name 与无前缀相对 name 不锚定", "pending_req_fr_config", "override_row_names_are_never_anchored"),
            ("单行 config 校验失败不阻塞其余槽位", "pending_req_fr_config", "schema_violation_fails_row_without_blocking"),
            ("查无 schema 的行跳过校验", "pending_req_fr_config", "absent_schema_skips_validation"),
            ("同一声明派生校验与 JSON Schema 投影", "pending_req_fr_config", "validation_and_projection_share_one_declaration"),
            ("超出受限子集的条件表达式 fail-closed", "pending_req_fr_config", "expression_outside_subset_rejects_document"),
            ("env 默认链与相等比较逐值求值", "pending_req_fr_config", "env_default_chain_matches_dsh_semantics"),
            ("裸 env 值读取作为配置值", "pending_req_fr_config", "bare_env_read_is_null_when_absent"),
            ("profile-context 布尔门控", "pending_req_fr_config", "profile_context_boolean_with_negation"),
            ("disabled 键接受 !!js 表达式", "pending_req_fr_config", "disabled_accepts_a_js_expression"),
            ("深嵌套表达式被拒绝而不溢出栈", "pending_req_fr_config", "deep_nesting_is_refused_without_overflowing_the_stack"),
            ("相等运算符按 JS 松比较求值", "pending_req_fr_config", "loose_equality_follows_the_js_coercion_table"),
            ("未被选中的分支不参与求值", "pending_req_fr_config", "unselected_branches_are_never_evaluated"),
            (".env 空键与 NUL 字节被拒绝", "pending_req_fr_config", "a_nul_in_a_layer_is_refused_instead_of_truncated"),
            (".env 非 UTF-8 按替换语义解析", "pending_req_fr_config", "a_non_utf8_layer_parses_under_lossy_semantics"),
            ("home 路径折叠父段后统一判等", "pending_req_fr_config", "resolve_home_folds_parent_segments"),
            ("boot 路径展示组合警告", "pending_req_fr_config", "boot_surfaces_composition_warnings"),
            ("平台三元按字面语义求值", "pending_req_fr_config", "platform_ternary_and_equality"),
            ("第一方名解析为 wasm 被拒", "pending_req_fr_config", "first_party_wasm_resolution_is_rejected"),
            ("disabled 行使插件不装载", "pending_req_fr_config", "compiles_resolved_rows_and_excludes_disabled"),
            ("整行替换非键级合并", "pending_req_fr_config", "config_override_replaces_wholesale"),
            ("env 缺省表达式映射", "pending_req_fr_config", "env_default_chain_matches_dsh_semantics"),
            ("三层优先序", "pending_req_fr_config", "layered_three_layer_precedence_and_no_override"),
            ("已设名不被覆盖", "pending_req_fr_config", "layered_three_layer_precedence_and_no_override"),
            ("任一层违例两文件均不应用", "pending_req_fr_config", "layered_atomic_rejection_applies_neither_file"),
            ("读错误非 ENOENT 警告跳层", "pending_req_fr_config", "layer_missing_file_is_silent_and_read_error_warns_then_skips"),
            ("专名检查大小写不敏感", "pending_req_fr_config", "bootstrap_names_and_prefixes_case_insensitive"),
            ("cwd 即家目录时家层不读", "pending_req_fr_config", "layered_cwd_home_dedup_reads_directory_once"),
            ("env 解析方言对齐 Node util.parseEnv", "pending_req_fr_config", "parser_matches_node_parse_env_official_fixture"),
            ("dump 输出注释分层逐字同型", "pending_req_fr_config", "composes_layers_prints_verbatim_js_and_labels_sections"),
            ("default-only 恢复诊断不读不解析用户层", "pending_req_fr_config", "default_only_collects_bundle_layers_only_and_skips_broken_user_files"),
            ("from-default-profile 以出厂模板替换", "pending_req_fr_config", "from_default_profile_replaces_existing_profile"),
            ("块标量字符串含 tag 形文本逐字装载", "pending_req_fr_config", "block_scalar_tag_shaped_text_mounts_verbatim"),
            ("引号多行标量含 tag 形文本逐字装载", "pending_req_fr_config", "quoted_multiline_tag_shaped_text_mounts_verbatim"),
            ("识别位外结构值位 fail-closed（flow 式）", "pending_req_fr_config", "flow_style_js_tag_is_rejected_fail_closed"),
            ("异形键结构值位真实标签 fail-closed", "pending_req_fr_config", "exotic_structural_key_js_tag_fails_closed"),
            ("dump 内容行单叹号 js 逐字且整篇再 parse 等于挂载", "pending_req_fr_config", "dump_content_js_shaped_lines_survive_round_trip"),
            ("dump 命令输出来自真实装配", "pending_req_fr_config", "dump_config_and_schema_generated_from_real_assembly"),
            ("x-fr 扩展键与 entry 五态", "pending_req_fr_config", "x_fr_keys_and_entry_status_vocabulary"),
            ("complete 为假退出码 1", "pending_req_fr_config", "incomplete_schema_dump_exits_one"),
            ("default-only 不接受 --patch", "pending_req_fr_config", "dump_arg_validation_error_family"),
            ("dump 拒收 app 位置参数与未知旗标", "pending_req_fr_config", "dump_rejects_app_arguments_and_unknown_flags"),
            ("dump 参数校验错误族", "pending_req_fr_config", "dump_arg_validation_error_family"),
            ("dump-config-schema 流面分流", "pending_req_fr_config", "schema_dump_streams_json_and_diagnostics"),
            ("dump 致命错误单行诊断退出码 1", "pending_req_fr_config", "dump_fatal_error_prints_single_line_and_exits_one"),
            ("dump 之外的根调用面", "pending_req_fr_config", "root_dispatch_version_help_and_unknown_modes"),
            ("注册表命中投影 configN", "pending_req_fr_config", "registry_hit_projects_config_defs"),
            ("同名异 schema 投影分裂告警", "pending_req_fr_config", "ambiguous_name_splits_projections_and_warns"),
            ("查无 schema 标注 absent", "pending_req_fr_config", "absent_entries_reference_unknown_config"),
            # 16c batch 2: the six config groups land as the fr-shell and
            # fr-tools-builtin fr-schema declarations; each group's 默认+约束
            # scenario pair binds to the group's declaration pin test (one test
            # per group asserts every key's default and constraint face).
            ("config dsh-jobs-local maxConcurrentJobsPerOwner 默认", "pending_req_fr_config", "shell_config_pins_jobs_local_group"),
            ("config dsh-jobs-local maxConcurrentJobsPerOwner 约束", "pending_req_fr_config", "shell_config_pins_jobs_local_group"),
            ("config dsh-jobs-local retainBytes 默认", "pending_req_fr_config", "shell_config_pins_jobs_local_group"),
            ("config dsh-jobs-local retainBytes 约束", "pending_req_fr_config", "shell_config_pins_jobs_local_group"),
            ("config dsh-jobs-local settledRetainBytes 默认", "pending_req_fr_config", "shell_config_pins_jobs_local_group"),
            ("config dsh-jobs-local settledRetainBytes 约束", "pending_req_fr_config", "shell_config_pins_jobs_local_group"),
            ("config dsh-jobs-local pumpPollMs 默认", "pending_req_fr_config", "shell_config_pins_jobs_local_group"),
            ("config dsh-jobs-local pumpPollMs 约束", "pending_req_fr_config", "shell_config_pins_jobs_local_group"),
            ("config dsh-schedule deliveryHistoryDays 默认", "pending_req_fr_config", "builtin_config_pins_delivery_history_group"),
            ("config dsh-schedule deliveryHistoryDays 约束", "pending_req_fr_config", "builtin_config_pins_delivery_history_group"),
            ("config dsh-schedule deliveryHistoryRecords 默认", "pending_req_fr_config", "builtin_config_pins_delivery_history_group"),
            ("config dsh-schedule deliveryHistoryRecords 约束", "pending_req_fr_config", "builtin_config_pins_delivery_history_group"),
            ("config dsh-tool-jobs waitTimeoutMs 默认", "pending_req_fr_config", "builtin_config_pins_tool_jobs_group"),
            ("config dsh-tool-jobs waitTimeoutMs 约束", "pending_req_fr_config", "builtin_config_pins_tool_jobs_group"),
            ("config dsh-tool-jobs maxWaitTimeoutMs 默认", "pending_req_fr_config", "builtin_config_pins_tool_jobs_group"),
            ("config dsh-tool-jobs maxWaitTimeoutMs 约束", "pending_req_fr_config", "builtin_config_pins_tool_jobs_group"),
            ("config dsh-tool-jobs completionDelivery 默认", "pending_req_fr_config", "builtin_config_pins_tool_jobs_group"),
            ("config dsh-tool-jobs completionDelivery 约束", "pending_req_fr_config", "builtin_config_pins_tool_jobs_group"),
            ("config dsh-tool-todo allowParallelInProgress 默认", "pending_req_fr_config", "builtin_config_pins_todo_switch"),
            ("config dsh-tool-todo allowParallelInProgress 约束", "pending_req_fr_config", "builtin_config_pins_todo_switch"),
            # 16e batch 3b: the terminal-bash group rides the fr-shell row
            # (the two scenario-carried keys; the whole 16-key face is pinned
            # by the group test), the merged persistent family and the
            # tool-terminal group ride the fr-tools-builtin row.
            ("config dsh-terminal-bash backendType 默认", "pending_req_fr_config", "shell_config_pins_terminal_bash_group"),
            ("config dsh-terminal-bash backendType 约束", "pending_req_fr_config", "shell_config_pins_terminal_bash_group"),
            ("config dsh-terminal-bash shellDialect 默认", "pending_req_fr_config", "shell_config_pins_terminal_bash_group"),
            ("config dsh-terminal-bash shellDialect 约束", "pending_req_fr_config", "shell_config_pins_terminal_bash_group"),
            ("config dsh-tool-bash-persistent / dsh-tool-pwsh-persistent backendType 默认", "pending_req_fr_config", "builtin_config_pins_terminal_tool_group"),
            ("config dsh-tool-bash-persistent / dsh-tool-pwsh-persistent backendType 约束", "pending_req_fr_config", "builtin_config_pins_terminal_tool_group"),
            ("config dsh-tool-bash-persistent / dsh-tool-pwsh-persistent timeoutMs 默认", "pending_req_fr_config", "builtin_config_pins_terminal_tool_group"),
            ("config dsh-tool-bash-persistent / dsh-tool-pwsh-persistent timeoutMs 约束", "pending_req_fr_config", "builtin_config_pins_terminal_tool_group"),
            ("config dsh-tool-bash-persistent / dsh-tool-pwsh-persistent maxOutputChars 默认", "pending_req_fr_config", "builtin_config_pins_terminal_tool_group"),
            ("config dsh-tool-bash-persistent / dsh-tool-pwsh-persistent maxOutputChars 约束", "pending_req_fr_config", "builtin_config_pins_terminal_tool_group"),
            ("config dsh-tool-terminal enableRunInBackground 默认", "pending_req_fr_config", "builtin_config_pins_terminal_tool_group"),
            ("config dsh-tool-terminal enableRunInBackground 约束", "pending_req_fr_config", "builtin_config_pins_terminal_tool_group"),
            # Phase 22a：全量重生成后补录（此前为内联维护绑定，脚本图不全；
            # ask-user/plan-mode/session-query-sqlite/skill-filesystem 24 枚，来源 HEAD 对账）
            ("config dsh-plan-mode section 默认", "pending_req_fr_config", "builtin_config_pins_ask_user_plan_mode_and_read_bounds"),
            ("config dsh-plan-mode section 约束", "pending_req_fr_config", "builtin_config_pins_ask_user_plan_mode_and_read_bounds"),
            ("config dsh-session-query-sqlite journalMode 默认", "pending_req_fr_config", "builtin_config_pins_session_query_defaults"),
            ("config dsh-session-query-sqlite journalMode 约束", "pending_req_fr_config", "builtin_config_pins_session_query_probes"),
            ("config dsh-session-query-sqlite defaultLimit 默认", "pending_req_fr_config", "builtin_config_pins_session_query_defaults"),
            ("config dsh-session-query-sqlite defaultLimit 约束", "pending_req_fr_config", "builtin_config_pins_session_query_boundaries"),
            ("config dsh-session-query-sqlite maxLimit 默认", "pending_req_fr_config", "builtin_config_pins_session_query_defaults"),
            ("config dsh-session-query-sqlite maxLimit 约束", "pending_req_fr_config", "builtin_config_pins_session_query_boundaries"),
            ("config dsh-session-query-sqlite snippetChars 默认", "pending_req_fr_config", "builtin_config_pins_session_query_defaults"),
            ("config dsh-session-query-sqlite snippetChars 约束", "pending_req_fr_config", "builtin_config_pins_ask_user_plan_mode_and_read_bounds"),
            ("config dsh-session-query-sqlite persistedReadConcurrency 默认", "pending_req_fr_config", "builtin_config_pins_session_query_defaults"),
            ("config dsh-session-query-sqlite persistedReadConcurrency 约束", "pending_req_fr_config", "builtin_config_pins_ask_user_plan_mode_and_read_bounds"),
            ("config dsh-session-query-sqlite preparedSessionCacheSize 默认", "pending_req_fr_config", "builtin_config_pins_session_query_defaults"),
            ("config dsh-session-query-sqlite preparedSessionCacheSize 约束", "pending_req_fr_config", "builtin_config_pins_session_query_boundaries"),
            ("config dsh-skill-filesystem providerName 默认", "pending_req_fr_config", "builtin_config_pins_skill_groups"),
            ("config dsh-skill-filesystem providerName 约束", "pending_req_fr_config", "builtin_config_pins_skill_groups"),
            ("config dsh-tool-ask-user mode 默认", "pending_req_fr_config", "builtin_config_pins_ask_user_plan_mode_and_read_bounds"),
            ("config dsh-tool-ask-user mode 约束", "pending_req_fr_config", "builtin_config_pins_ask_user_plan_mode_and_read_bounds"),
            ("config dsh-tool-ask-user timeout 默认", "pending_req_fr_config", "builtin_config_pins_ask_user_plan_mode_and_read_bounds"),
            ("config dsh-tool-ask-user timeout 约束", "pending_req_fr_config", "builtin_config_pins_ask_user_plan_mode_and_read_bounds"),
            ("config dsh-tool-session-query maxSearchResults 默认", "pending_req_fr_config", "builtin_config_pins_session_query_defaults"),
            ("config dsh-tool-session-query maxSearchResults 约束", "pending_req_fr_config", "builtin_config_pins_session_query_probes"),
            ("config dsh-tool-session-query searchTimeoutMs 默认", "pending_req_fr_config", "builtin_config_pins_session_query_defaults"),
            ("config dsh-tool-session-query searchTimeoutMs 约束", "pending_req_fr_config", "builtin_config_pins_session_query_probes"),
            ('config dsh-agent-loop maxParallelToolCalls 默认', 'pending_req_fr_config', 'agent_loop_config_pins_the_parallel_cap'),
            ('config dsh-agent-loop maxParallelToolCalls 约束', 'pending_req_fr_config', 'agent_loop_config_pins_the_parallel_cap'),
            ('config dsh-agent-loop agents 默认', 'pending_req_fr_config', 'agent_loop_config_pins_the_agents_row'),
            ('config dsh-agent-loop agents 约束', 'pending_req_fr_config', 'agent_loop_config_pins_the_agents_row'),
            ('config dsh-credentials-local watch 默认', 'pending_req_fr_config', 'credentials_local_config_pins_the_document_and_watch_rows'),
            ('config dsh-credentials-local watch 约束', 'pending_req_fr_config', 'credentials_local_config_pins_the_document_and_watch_rows'),
            ('config dsh-credentials-local debounceMs 默认', 'pending_req_fr_config', 'credentials_local_config_pins_the_document_and_watch_rows'),
            ('config dsh-credentials-local debounceMs 约束', 'pending_req_fr_config', 'credentials_local_config_pins_the_document_and_watch_rows'),
            ('config dsh-agent-instructions projectRootMarkers 默认', 'pending_req_fr_config', 'system_prompt_config_pins_the_presentation_and_instruction_bounds'),
            ('config dsh-agent-instructions projectRootMarkers 约束', 'pending_req_fr_config', 'system_prompt_config_pins_the_presentation_and_instruction_bounds'),
            ('config dsh-agent-instructions maxBytes 默认', 'pending_req_fr_config', 'system_prompt_config_pins_the_presentation_and_instruction_bounds'),
            ('config dsh-agent-instructions maxBytes 约束', 'pending_req_fr_config', 'system_prompt_config_pins_the_presentation_and_instruction_bounds'),
            ('config dsh-agent-instructions maxSourceBytes 默认', 'pending_req_fr_config', 'system_prompt_config_pins_the_presentation_and_instruction_bounds'),
            ('config dsh-agent-instructions maxSourceBytes 约束', 'pending_req_fr_config', 'system_prompt_config_pins_the_presentation_and_instruction_bounds'),
            ('config dsh-system-prompt includeHarnessIdentity 默认', 'pending_req_fr_config', 'system_prompt_config_pins_the_presentation_and_instruction_bounds'),
            ('config dsh-system-prompt includeHarnessIdentity 约束', 'pending_req_fr_config', 'system_prompt_config_pins_the_presentation_and_instruction_bounds'),
            ('config dsh-system-prompt includeRuntimeContext 默认', 'pending_req_fr_config', 'system_prompt_config_pins_the_presentation_and_instruction_bounds'),
            ('config dsh-system-prompt includeRuntimeContext 约束', 'pending_req_fr_config', 'system_prompt_config_pins_the_presentation_and_instruction_bounds'),
            ('config dsh-agent-tool-presentation / dsh-tools mode 默认', 'pending_req_fr_config', 'tools_config_pins_mode_and_sub_call_cap'),
            ('config dsh-agent-tool-presentation / dsh-tools mode 约束', 'pending_req_fr_config', 'tools_config_pins_mode_and_sub_call_cap'),
            ('config dsh-agent-tool-presentation / dsh-tools maxParallelSubCalls 默认', 'pending_req_fr_config', 'tools_config_pins_mode_and_sub_call_cap'),
            ('config dsh-agent-tool-presentation / dsh-tools maxParallelSubCalls 约束', 'pending_req_fr_config', 'tools_config_pins_mode_and_sub_call_cap'),
            ('config dsh-attachment-local dshHome 默认', 'pending_req_fr_config', 'attachment_config_pins_the_image_limits'),
            ('config dsh-attachment-local dshHome 约束', 'pending_req_fr_config', 'attachment_config_pins_the_image_limits'),
            ('config dsh-attachment-local maxImageBytes 默认', 'pending_req_fr_config', 'attachment_config_pins_the_image_limits'),
            ('config dsh-attachment-local maxImageBytes 约束', 'pending_req_fr_config', 'attachment_config_pins_the_image_limits'),
            ('config dsh-attachment-local maxImagesPerMessage 默认', 'pending_req_fr_config', 'attachment_config_pins_the_image_limits'),
            ('config dsh-attachment-local maxImagesPerMessage 约束', 'pending_req_fr_config', 'attachment_config_pins_the_image_limits'),
            ('config dsh-attachment-local maxMessageImageBytes 默认', 'pending_req_fr_config', 'attachment_config_pins_the_image_limits'),
            ('config dsh-attachment-local maxMessageImageBytes 约束', 'pending_req_fr_config', 'attachment_config_pins_the_image_limits'),
            ('config dsh-attachment-local maxImagePixels 默认', 'pending_req_fr_config', 'attachment_config_pins_the_image_limits'),
            ('config dsh-attachment-local maxImagePixels 约束', 'pending_req_fr_config', 'attachment_config_pins_the_image_limits'),
            ('config dsh-attachment-local maxImageDimension 默认', 'pending_req_fr_config', 'attachment_config_pins_the_image_limits'),
            ('config dsh-attachment-local maxImageDimension 约束', 'pending_req_fr_config', 'attachment_config_pins_the_image_limits'),
            ('config dsh-bash-local（执行器默认值真源） cwd 默认', 'pending_req_fr_config', 'shell_config_pins_the_bash_local_group'),
            ('config dsh-bash-local（执行器默认值真源） cwd 约束', 'pending_req_fr_config', 'shell_config_pins_the_bash_local_group'),
            ('config dsh-bash-local（执行器默认值真源） timeoutMs 默认', 'pending_req_fr_config', 'shell_config_pins_the_bash_local_group'),
            ('config dsh-bash-local（执行器默认值真源） timeoutMs 约束', 'pending_req_fr_config', 'shell_config_pins_the_bash_local_group'),
            ('config dsh-bash-local（执行器默认值真源） maxTimeoutMs 默认', 'pending_req_fr_config', 'shell_config_pins_the_bash_local_group'),
            ('config dsh-bash-local（执行器默认值真源） maxTimeoutMs 约束', 'pending_req_fr_config', 'shell_config_pins_the_bash_local_group'),
            ('config dsh-bash-local（执行器默认值真源） maxOutputBytes 默认', 'pending_req_fr_config', 'shell_config_pins_the_bash_local_group'),
            ('config dsh-bash-local（执行器默认值真源） maxOutputBytes 约束', 'pending_req_fr_config', 'shell_config_pins_the_bash_local_group'),
            ('config dsh-compaction-basic auto 默认', 'pending_req_fr_config', 'uses_low_friction_service_wide_defaults'),
            ('config dsh-compaction-basic auto 约束', 'pending_req_fr_config', 'rejects_invalid_top_level_values'),
            ('config dsh-compaction-basic thresholdRatio 默认', 'pending_req_fr_config', 'uses_low_friction_service_wide_defaults'),
            ('config dsh-compaction-basic thresholdRatio 约束', 'pending_req_fr_config', 'rejects_invalid_top_level_values'),
            ('config dsh-compaction-basic headroomTokens 默认', 'pending_req_fr_config', 'uses_low_friction_service_wide_defaults'),
            ('config dsh-compaction-basic headroomTokens 约束', 'pending_req_fr_config', 'rejects_invalid_top_level_values'),
            ('config dsh-compaction-basic retainRatio 默认', 'pending_req_fr_config', 'uses_low_friction_service_wide_defaults'),
            ('config dsh-compaction-basic retainRatio 约束', 'pending_req_fr_config', 'rejects_invalid_top_level_values'),
            ('config dsh-compaction-basic compactionRetries 默认', 'pending_req_fr_config', 'uses_low_friction_service_wide_defaults'),
            ('config dsh-compaction-basic compactionRetries 约束', 'pending_req_fr_config', 'rejects_invalid_top_level_values'),
            ('config dsh-compaction-basic maxOverflowRetries 默认', 'pending_req_fr_config', 'uses_low_friction_service_wide_defaults'),
            ('config dsh-compaction-basic maxOverflowRetries 约束', 'pending_req_fr_config', 'rejects_invalid_top_level_values'),
            ('config dsh-compaction-tool-result-pruner thresholdChars 默认', 'pending_req_fr_config', 'compaction_config_pins_the_pruner_and_spill_defaults'),
            ('config dsh-compaction-tool-result-pruner thresholdChars 约束', 'pending_req_fr_config', 'compaction_config_pins_the_pruner_and_spill_defaults'),
            ('config dsh-compaction-tool-result-pruner headChars 默认', 'pending_req_fr_config', 'compaction_config_pins_the_pruner_and_spill_defaults'),
            ('config dsh-compaction-tool-result-pruner headChars 约束', 'pending_req_fr_config', 'compaction_config_pins_the_pruner_and_spill_defaults'),
            ('config dsh-compaction-tool-result-pruner tailChars 默认', 'pending_req_fr_config', 'compaction_config_pins_the_pruner_and_spill_defaults'),
            ('config dsh-compaction-tool-result-pruner tailChars 约束', 'pending_req_fr_config', 'compaction_config_pins_the_pruner_and_spill_defaults'),
            ('config dsh-headless task 默认', 'pending_req_fr_config', 'bare_hyphen_is_the_stdin_marker'),
            ('config dsh-headless task 约束', 'pending_req_fr_config', 'double_dash_turns_the_rest_into_operands'),
            ('config dsh-headless sessionId 默认', 'pending_req_fr_config', 'task_words_join_and_json_defaults_off'),
            ('config dsh-headless sessionId 约束', 'pending_req_fr_config', 'session_id_keeps_whitespace_but_rejects_blank'),
            ('config dsh-headless json 默认', 'pending_req_fr_config', 'task_words_join_and_json_defaults_off'),
            ('config dsh-headless json 约束', 'pending_req_fr_config', 'boolean_flag_with_attached_value_is_unknown_but_raw_scan_stays_off'),
            ('config dsh-llm-deepseek-api-key apiKeyEnv 默认', 'pending_req_fr_config', 'deepseek_config_pins_the_api_key_env_default'),
            ('config dsh-llm-deepseek-api-key apiKeyEnv 约束', 'pending_req_fr_config', 'deepseek_config_pins_the_api_key_env_default'),
            ('config dsh-mcp-client（stdio 与 streamable-http 两变体） serverName 默认', 'pending_req_fr_config', 'server_name_pattern_and_uniqueness_enforced'),
            ('config dsh-mcp-client（stdio 与 streamable-http 两变体） serverName 约束', 'pending_req_fr_config', 'server_name_pattern_and_uniqueness_enforced'),
            ('config dsh-mcp-client（stdio 与 streamable-http 两变体） maxInstructionBytes 默认', 'pending_req_fr_config', 'kebab_case_stdio_config_decodes_with_defaults'),
            ('config dsh-mcp-client（stdio 与 streamable-http 两变体） maxInstructionBytes 约束', 'pending_req_fr_config', 'camel_case_keys_refuse'),
            ('config dsh-permission-presets presets 默认', 'pending_req_fr_config', 'permission_presets_config_pins_the_table'),
            ('config dsh-permission-presets presets 约束', 'pending_req_fr_config', 'permission_presets_config_pins_the_table'),
            ('config dsh-permission-presets defaultPreset 默认', 'pending_req_fr_config', 'permission_presets_config_pins_the_table'),
            ('config dsh-permission-presets defaultPreset 约束', 'pending_req_fr_config', 'permission_presets_config_pins_the_table'),
            ('config dsh-ptc-runtime-node launch 默认', 'pending_req_fr_config', 'launch_config_parses_and_validates'),
            ('config dsh-ptc-runtime-node executionMode 默认', 'pending_req_fr_config', 'ptc_config_pins_the_dsh_runtime_defaults'),
            ('config dsh-ptc-runtime-node launch 约束', 'pending_req_fr_config', 'launch_config_parses_and_validates'),
            ('config dsh-ptc-runtime-node executionMode 约束', 'pending_req_fr_config', 'ptc_config_pins_the_dsh_runtime_defaults'),
            ('config dsh-repeat-tool-reminder thresholds 默认', 'pending_req_fr_config', 'repeat_reminder_config_pins_the_ladder'),
            ('config dsh-repeat-tool-reminder thresholds 约束', 'pending_req_fr_config', 'repeat_reminder_config_pins_the_ladder'),
            ('config dsh-repeat-tool-reminder argumentsPreviewChars 默认', 'pending_req_fr_config', 'repeat_reminder_config_pins_the_ladder'),
            ('config dsh-repeat-tool-reminder argumentsPreviewChars 约束', 'pending_req_fr_config', 'repeat_reminder_config_pins_the_ladder'),
            ('config dsh-sandbox-policy mode 默认', 'pending_req_fr_config', 'sandbox_config_pins_the_default_mode'),
            ('config dsh-sandbox-policy mode 约束', 'pending_req_fr_config', 'sandbox_config_pins_the_default_mode'),
            ('config dsh-sandbox-policy workspaceRoot 默认', 'pending_req_fr_config', 'sandbox_config_pins_the_default_mode'),
            ('config dsh-sandbox-policy workspaceRoot 约束', 'pending_req_fr_config', 'sandbox_config_pins_the_default_mode'),
            ('config dsh-session-persistence-jsonl root 默认', 'pending_req_fr_config', 'session_config_pins_root_and_list_concurrency'),
            ('config dsh-session-persistence-jsonl root 约束', 'pending_req_fr_config', 'session_config_pins_root_and_list_concurrency'),
            ('config dsh-session-persistence-jsonl listConcurrency 默认', 'pending_req_fr_config', 'session_config_pins_root_and_list_concurrency'),
            ('config dsh-session-persistence-jsonl listConcurrency 约束', 'pending_req_fr_config', 'session_config_pins_root_and_list_concurrency'),
            ('config dsh-spill-local cleanupPeriodDays 默认', 'pending_req_fr_config', 'compaction_config_pins_the_pruner_and_spill_defaults'),
            ('config dsh-spill-local cleanupPeriodDays 约束', 'pending_req_fr_config', 'compaction_config_pins_the_pruner_and_spill_defaults'),
            ('config dsh-spill-policy maxInlineTokens 默认', 'pending_req_fr_config', 'compaction_config_pins_the_pruner_and_spill_defaults'),
            ('config dsh-spill-policy maxInlineTokens 约束', 'pending_req_fr_config', 'compaction_config_pins_the_pruner_and_spill_defaults'),
            ('config dsh-subagent maxActiveSubagents 默认', 'pending_req_fr_config', 'subagent_config_pins_the_dsh_capacity_defaults'),
            ('config dsh-subagent maxActiveSubagents 约束', 'pending_req_fr_config', 'subagent_config_pins_the_dsh_capacity_defaults'),
            ('config dsh-subagent maxDepth 默认', 'pending_req_fr_config', 'subagent_config_pins_the_dsh_capacity_defaults'),
            ('config dsh-subagent maxDepth 约束', 'pending_req_fr_config', 'subagent_config_pins_the_dsh_capacity_defaults'),
            ('config dsh-tool-bash / dsh-tool-pwsh enableRunInBackground 默认', 'pending_req_fr_config', 'builtin_config_pins_search_and_background_defaults'),
            ('config dsh-tool-bash / dsh-tool-pwsh enableRunInBackground 约束', 'pending_req_fr_config', 'builtin_config_pins_search_and_background_defaults'),
            ('config dsh-tool-bash / dsh-tool-pwsh promoteOnTimeout 默认', 'pending_req_fr_config', 'builtin_config_pins_search_and_background_defaults'),
            ('config dsh-tool-bash / dsh-tool-pwsh promoteOnTimeout 约束', 'pending_req_fr_config', 'builtin_config_pins_search_and_background_defaults'),
            ('config dsh-tool-fs-search sampleOverCapGlobResults 默认', 'pending_req_fr_config', 'builtin_config_pins_search_and_background_defaults'),
            ('config dsh-tool-str-replace-editor maxOutputChars 默认', 'pending_req_fr_config', 'builtin_config_pins_search_and_background_defaults'),
            ('config dsh-tool-fs-search sampleOverCapGlobResults 约束', 'pending_req_fr_config', 'builtin_config_pins_search_and_background_defaults'),
            ('config dsh-tool-str-replace-editor maxOutputChars 约束', 'pending_req_fr_config', 'builtin_config_pins_search_and_background_defaults'),
            ('config dsh-tool-subagent provider 默认', 'pending_req_fr_config', 'subagent_config_pins_the_dsh_capacity_defaults'),
            ('config dsh-tool-subagent toolName 默认', 'pending_req_fr_config', 'subagent_config_pins_the_dsh_capacity_defaults'),
            ('config dsh-tool-subagent provider 约束', 'pending_req_fr_config', 'subagent_config_pins_the_dsh_capacity_defaults'),
            ('config dsh-tool-subagent toolName 约束', 'pending_req_fr_config', 'subagent_config_pins_the_dsh_capacity_defaults'),
            ('默认值 provider', 'pending_req_fr_config', 'entry_facts_injected_through_document_rows'),
            ('默认值 model', 'pending_req_fr_config', 'entry_facts_injected_through_document_rows'),
            ('默认值 permission-mode', 'pending_req_fr_config', 'the_baked_default_maps_the_bundle_expression'),
            ('默认值 approval-policy', 'pending_req_fr_config', 'the_baked_default_follows_the_bundle_expression'),
            ('默认值 bash timeout-ms', 'pending_req_fr_config', 'bundle_row_overrides_the_bash_timeout'),
            ('默认值 repeat-thresholds', 'pending_req_fr_config', 'gentle_then_detailed_escalation'),
            ('默认值 argumentsPreviewChars', 'pending_req_fr_config', 'repeat_reminder_config_pins_the_ladder'),
            ('默认值 sample-over-cap-glob-results', 'pending_req_fr_config', 'headless_bundle_carries_the_frozen_defaults'),
            ('默认值 allow-parallel-in-progress', 'pending_req_fr_config', 'headless_bundle_carries_the_frozen_defaults'),
            ('默认值 pruner threshold', 'pending_req_fr_config', 'compaction_config_pins_the_pruner_and_spill_defaults'),
            ('默认值 pruner head', 'pending_req_fr_config', 'compaction_config_pins_the_pruner_and_spill_defaults'),
            ('默认值 pruner tail', 'pending_req_fr_config', 'compaction_config_pins_the_pruner_and_spill_defaults'),
            ('默认值 spill max-inline-tokens', 'pending_req_fr_config', 'headless_bundle_carries_the_frozen_defaults'),
            ('默认值 agent-instructions maxBytes', 'pending_req_fr_config', 'system_prompt_config_pins_the_presentation_and_instruction_bounds'),
            ('默认值 projection-cache', 'pending_req_fr_config', 'headless_bundle_carries_the_frozen_defaults'),
            ('默认值 tools 默认 mode', 'pending_req_fr_config', 'tools_config_pins_mode_and_sub_call_cap'),
            ('默认值 storage-domain backend', 'pending_req_fr_config', 'storage_config_pins_the_json_backend'),
            ('默认值 PTC execution-mode', 'pending_req_fr_config', 'config_defaults_match_dsh'),
            ('默认值 PTC timeoutMs', 'pending_req_fr_config', 'config_defaults_match_dsh'),
            ('默认值 PTC maxTimeoutMs', 'pending_req_fr_config', 'config_defaults_match_dsh'),
            ('默认值 PTC maxOutputBytes', 'pending_req_fr_config', 'config_defaults_match_dsh'),
            ('默认值 PTC maxOldGenerationSizeMb', 'pending_req_fr_config', 'config_defaults_match_dsh'),
            ('默认值 PTC maxMessageBytes', 'pending_req_fr_config', 'config_defaults_match_dsh'),
            ('默认值 PTC maxPendingCalls', 'pending_req_fr_config', 'config_defaults_match_dsh'),
            ('默认值 PTC graceMs', 'pending_req_fr_config', 'config_defaults_match_dsh'),
            ('默认值 max-parallel-sub-calls', 'pending_req_fr_config', 'default_sub_call_cap_matches_the_dsh_default'),
            ('默认值 maxParallelToolCalls', 'pending_req_fr_config', 'the_parallel_cap_carries_the_dsh_default'),
            ('默认值 retry maxRetries', 'pending_req_fr_config', 'retry_policy_defaults_and_local_delay'),
            ('默认值 retry backoff initial', 'pending_req_fr_config', 'retry_policy_defaults_and_local_delay'),
            ('默认值 retry backoff max', 'pending_req_fr_config', 'retry_policy_defaults_and_local_delay'),
            ('FR_PERMISSION_MODE 覆盖默认权限模式', 'pending_req_fr_config', 'the_baked_default_maps_the_bundle_expression'),
            ('宿主按子命令装配对应入口 profile', 'pending_req_fr_config', 'headless_assembly_boots_real_dylibs'),
            ('事件泵转发入口信号', 'pending_req_fr_config', 'event_pump_delivers_listened_events'),
            ('装配产物不含 builtin source', 'pending_req_fr_config', 'assembly_manifest_has_no_builtin_sources'),
            ('会话 realm 域内解析不外泄', 'pending_req_fr_config', 'headless_spawn_places_the_child_session_in_its_own_realm'),
            ('dump-config 插件树与 dsh base patch 同型', 'pending_req_fr_config', 'dump_config_and_schema_generated_from_real_assembly'),
            ('dylib 与 wasm source 行装载', 'pending_req_fr_config', 'compiles_resolved_rows_and_excludes_disabled'),
            ('bootstrap 专名拒绝与代理例外', 'pending_req_fr_config', 'bootstrap_names_are_rejected_everywhere_except_home_proxies'),
            ('materialize 与环境快照双轨', 'pending_req_fr_config', 'layered_materializes_and_snapshots_in_one_pass'),
            ('第一方 dylib 工件缺失启动失败', 'pending_req_fr_config', 'missing_first_party_artifact_enters_failures'),
            ('插件经 Invoker 通道接入', 'pending_req_fr_config', 'dylib_artifact_loads_and_serves_the_vocabulary_service'),
            ('激活期链接副本再校验 fail-closed', 'pending_req_fr_config', 'activation_revalidation_refuses_foreign_keys'),
            ('profile 选择与缩写', 'pending_req_fr_config', 'profile_flag_and_shorthand_select_the_same_profile'),
            ('未配置时关键默认值生效', 'pending_req_fr_config', 'unconfigured_startup_resolves_the_critical_defaults'),
            ('全表默认值逐项生效', 'pending_req_fr_config', 'unconfigured_startup_resolves_the_full_default_table'),
            ('必需 id 失败拒启动与其余继续', 'pending_req_fr_config', 'required_slot_failure_fails_startup_while_non_required_warns'),
            ('缺注入服务 pending', 'pending_req_fr_config', 'missing_inject_pends_non_required_and_fails_required'),
            ('重复收敛产出 unchanged', 'pending_req_fr_config', 'repeated_convergence_reports_only_unchanged'),
            ('装配树名单 diff', 'pending_req_fr_config', 'default_assembly_matches_the_frozen_m1_manifest'),
        ]


        def main() -> None:
            lines = SPEC.read_text(encoding="utf-8").splitlines(keepends=True)
            bound = 0
            for title, expected, new in PAIRS:
                hits = [i for i, l in enumerate(lines) if l.startswith(f"Scenario: {title}\n")]
                if len(hits) != 1:
                    raise SystemExit(f"scenario title not unique: {title!r} -> {len(hits)} hits")
                si = hits[0]
                ti = next(i for i in range(si + 1, len(lines)) if lines[i].startswith("  Test: "))
                current = lines[ti].removeprefix("  Test: ").strip()
                if current == new:
                    continue
                if not current.startswith(expected):
                    raise SystemExit(f"{title!r}: expected selector {expected!r}, found {current!r}")
                lines[ti] = f"  Test: {new}\n"
                bound += 1
            if bound == 0 and len(PAIRS) > 0:
                return
            SPEC.write_text("".join(lines), encoding="utf-8")
        main()
        return 0
    finally:
        sys.argv = _saved_argv

def _cmd_bind_prompt(argv):
    """Bind prompt task-contract scenarios to test selectors."""
    import sys
    _saved_argv = sys.argv
    sys.argv = [sys.argv[0], *argv]
    try:
        """Bind implemented fr-system-prompt scenarios in the PROMPT task contract
        to real cargo test selectors (slice 8 batch 3, 2026-10-28; Q90-A ruling:
        table-value scenarios bind the full-table pins, behavior scenarios carry
        their own short names).

        Binding discipline (doc/binding-audit.md section 7 — binding every selector
        through this script means accepting all eight rules):

        1. One test bound to several scenarios must assert every clause of each
           scenario's Then; partial coverage stays pending.
        2. Every input the scenario Given names must appear in the test fixtures —
           no "equivalent" stand-ins.
        3. Comments claiming assertions never count; the audit judges code asserts.
        4. No println / zero-assert probes in any commit.
        5. Before committing, diff the per-file `#[test]` list against this map;
           names and counts must match.
        6. Mappings above two scenarios need a verification entry in the audit book
           first (doc/binding-audit.md section 10 covers this batch).
        7. A Then half-covered by a module still awaiting its owning slice never
           binds (no premature bindings).
        8. A Then conflicting with dsh truth goes to contract-errata ruling first;
           never bind the implementation side.

        Idempotent: each pair asserts the current selector before replacing, so
        re-running after `draft-specs` regeneration re-applies the binding map.
        The working-directory context scenario joined at 16f batch 2 step 1
        (the endpoint test `context_tracks_the_working_directory` proves the
        set-then-assemble reflect clause).

        Multi-clause composites added with this batch (each asserts every clause of
        its scenario's Then in one test): interpolation_and_tool_order_recompose_
        the_assembly, equal_orders_and_unlisted_tools_sort_deterministically,
        loader_enforces_size_budget_dedup_and_root_markers,
        complete_conflict_and_refresh_context_only,
        touched_changes_reinject_and_deletions_remove, plus the always-on
        orders_tables_match_the_dsh_values twin in tests/prompts_verify.rs.
        """

        import sys
        from pathlib import Path

        SPEC = Path("specs/generated/task-req-fr-prompt-requirement.spec.md")

        # (scenario title, new selector)
        PAIRS = [
            ("变量插值与 tool-order 重排", "interpolation_and_tool_order_recompose_the_assembly"),
            ("section 全序与 dsh 源一致", "orders_tables_match_the_dsh_values"),
            ("身份句默认渲染", "constructor_registers_identity_and_both_personas"),
            ("身份句可关闭与前缀", "constructor_omits_identity_when_disabled"),
            ("项目指令进入 agent-instructions", "compose_emits_the_baseline_frame"),
            ("提示词常量与 dsh 源逐字一致", "generated_constants_match_the_dsh_sources"),
            ("plan-mode 文案与 base patch 逐字", "generated_constants_match_the_dsh_sources"),
            ("无 AGENTS.md 不产生空 section", "compose_without_instructions_returns_none"),
            ("同序工具名排序与未列工具", "equal_orders_and_unlisted_tools_sort_deterministically"),
            ("注入为 user 消息 system-reminder 帧", "compose_emits_the_baseline_frame"),
            ("变更与删除再注入", "touched_changes_reinject_and_deletions_remove"),
            ("尺寸门控与去重", "loader_enforces_size_budget_dedup_and_root_markers"),
            ("complete section 唯一", "complete_conflict_and_refresh_context_only"),
            ("interpolate false 保留字面", "interpolate_false_keeps_literal_text"),
            ("working-directory context 跟随 cwd", "context_tracks_the_working_directory"),
        ]

        # The 32 per-entry SECTION_ORDERS table scenarios all bind the one
        # full-table pin (Q90-A: table-value scenarios bind full-table pins; the
        # audit book's section 10 carries the verification entry).
        SECTION_ORDER_NAMES = [
            "HARNESS_IDENTITY", "DEPLOYMENT_PERSONA_PREFIX", "PLAN_POLICY",
            "TEAM_POLICY", "PTC_ONLY", "FILE_REFERENCE", "TOOL_BASH", "TOOL_PWSH",
            "TOOL_READ", "TOOL_WRITE", "TOOL_EDIT", "TOOL_GLOB", "TOOL_GREP",
            "TOOL_JOBS", "TOOL_PTY", "TOOL_WEB_SEARCH", "TOOL_WEB_FETCH", "TOOL_LSP",
            "TOOL_SESSION_QUERY", "TOOL_GOAL", "TOOL_WORKFLOW", "TOOL_RALPH",
            "TOOL_SUBAGENT", "TOOL_REPORT", "TOOL_COMPUTER_USE", "MCP_SERVERS",
            "TOOLS_SDK", "DELIVERABLE_FILE_REFERENCES", "STRUCTURED_OUTPUT",
            "HARNESS_SOURCE", "WEB_SURFACE", "DEPLOYMENT_PERSONA_SUFFIX",
        ]
        for name in SECTION_ORDER_NAMES:
            PAIRS.append((f"section {name} 序值", "orders_tables_match_the_dsh_values"))


        def main() -> None:
            lines = SPEC.read_text(encoding="utf-8").splitlines(keepends=True)
            bound = 0
            for title, new in PAIRS:
                hits = [i for i, line in enumerate(lines) if line.rstrip("\n") == f"Scenario: {title}"]
                if len(hits) != 1:
                    raise SystemExit(f"scenario title not unique: {title} ({len(hits)} hits)")
                index = hits[0] + 1
                if not lines[index].startswith("  Test: "):
                    raise SystemExit(f"no Test line under: {title}")
                current = lines[index].removeprefix("  Test: ").strip()
                if current == new:
                    continue
                if not current.startswith("pending_req_fr_prompt"):
                    raise SystemExit(f"{title}: already bound to {current}, refusing to rebind")
                lines[index] = f"  Test: {new}\n"
                bound += 1
            SPEC.write_text("".join(lines), encoding="utf-8")
            sys.stdout.write(
                f"applied {bound} changes ({len(PAIRS)} total in map, rest already bound)\n"
            )
        main()
        return 0
    finally:
        sys.argv = _saved_argv

def _cmd_bind_session(argv):
    """Bind session task-contract scenarios to test selectors."""
    import sys
    _saved_argv = sys.argv
    sys.argv = [sys.argv[0], *argv]
    try:
        """Bind implemented fr-session scenarios in the SESSION task contract to real
        cargo test selectors (slice E/F, 2026-10-23).

        Binding discipline (doc/binding-audit.md section 7 — binding every selector
        through this script means accepting all eight rules):

        1. One test bound to several scenarios must assert every clause of each
           scenario's Then; partial coverage stays pending.
        2. Every input the scenario Given names must appear in the test fixtures —
           no "equivalent" stand-ins.
        3. Comments claiming assertions never count; the audit judges code asserts.
        4. No println / zero-assert probes in any commit.
        5. Before committing, diff the per-file `#[test]` list against this map;
           names and counts must match.
        6. Mappings above two scenarios need a verification entry in the audit book
           first.
        7. A Then half-covered by an unimplemented module never binds (no premature
           bindings).
        8. A Then conflicting with dsh truth goes to contract-errata ruling first;
           never bind the implementation side.

        Idempotent CONFIG-pattern binding: each pair asserts the current selector
        before replacing, so re-running after `draft-specs` regeneration re-applies
        the binding map. Scenarios whose behavior has no proving test yet are
        deliberately left pending_* (never bind a selector that does not assert the
        scenario's Then): title/session store, title LLM, system-prompt routing,
        filename/header generation mismatch, request/header reason enumeration,
        tool-schema order sensitivity, the plugin-owned event types awaiting their
        owning plugins (approval/*, tool/ptc-dispatch*), the two-level abort codes
        and the tool gate (agent-loop halves, withdrawn by F11/F13).
        """

        from pathlib import Path

        SPEC = Path("specs/generated/task-req-fr-session-v4.spec.md")

        # (scenario title, new selector)
        PAIRS = [
            ("v4 会话写入与读取回环", "materialize_append_read_round_trips_plain_and_zstd"),
            ("zstd 压缩回环", "materialize_append_read_round_trips_plain_and_zstd"),
            ("crash 孤儿 turn 的 interrupted 关闭", "crash_orphan_turn_with_no_step_closes_with_interrupted_only"),
            ("fork seed 的 forked 关闭", "fork_seed_marks_cut_and_closes_open_turn_with_forked_closers"),
            ("fork 会话拒绝被续用", "subagent_and_fork_lineages_are_refused"),  # Phase 19：fr-headless adopt.rs 四拒之 subagent/fork 臂
            ("user/message 直载形态", "user_message_data_is_the_message_itself"),
            ("非 v4 文件被拒绝", "foreign_versions_refuse_before_shape_checks"),
            ("写路径校验失败不发布后继文件", "write_path_validation_failure_publishes_nothing"),
            ("独占发布与回滚", "republishing_identical_log_adopts_and_divergent_refuses"),
            ("后继世代 EEXIST 逐字节比对", "republishing_identical_log_adopts_and_divergent_refuses"),
            ("zstd 撕裂尾恢复", "zstd_torn_tail_keeps_the_committed_prefix_and_classifies_the_frame"),
            ("abort 补合成 tool/result", "unstarted_call_closes_with_not_started_error_and_no_source_seqs"),
            ("两级补偿错误码与文案", "two_level_compensation_codes_and_wording"),  # 18f：双腿组合测试取代单腿 started_call 钉测
            ("未知必需事件拒绝重建", "restore_gate_refuses_unknown_required_and_enforces_the_cut"),
            ("扩展事件与 end-seed 参与回环", "fork_seed_round_trips_with_the_inherited_cut"),
            ("SessionHeader 逻辑九字段与磁盘六必需键", "header_round_trips_through_the_logical_shape"),
            ("携带 seedLength 的头被拒绝", "header_shape_guard_covers_the_whole_table"),
            ("非法 replace 被拒", "illegal_replace_is_rejected"),
            ("小数版本号按外来格式拒绝", "fractional_versions_refuse_instead_of_decoding_as_the_current_format"),
            ("非 developer 消息禁带 tool-change 块", "tool_change_blocks_outside_a_developer_message_are_rejected_at_write_time"),
            ("头部帧扫描不读完整日志", "the_header_scan_returns_before_the_writer_closes"),
            ("目录以原子模式创建", "directories_are_created_at_the_requested_mode_in_one_step"),
            ("有界并发门不丢唤醒", "the_permit_gate_never_loses_a_wakeup_across_a_release_race"),
            ("单帧解压输出受限", "a_frame_expanding_past_the_ceiling_is_refused"),
            ("resume 追加普通 end-seed 标记", "resume_appends_the_ordinary_end_seed_marker"),
            ("tool/result 替换越权", "tool_result_rewrite_may_change_only_content"),
            ("折叠编码回环", "decode_seq_ranges_expands_and_rejects"),
            ("继承切点取最后一个 tagged end-seed", "fork_seed_round_trips_with_the_inherited_cut"),
            ("激活期声明聚合为读路径已知集", "dylib_artifact_loads_and_serves_the_vocabulary_service"),
            ("重复声明同类型装配失败", "declare_accepts_new_types_and_refuses_duplicates"),
            ("plugin 记录写入读取回环", "plugin_record_grammar_and_retention"),
            ("非 plugin: 语法类型拒绝", "plugin_record_grammar_and_retention"),
            ("series 重置基线弃 prefix reuse", "series_reset_drops_prefix_reuse"),
            ("tool-addition 经 headerSeq 解析进 updates", "additions_resolve_through_header_seq_into_updates"),
            ("deriveMessages 两次重建逐字节一致", "derive_messages_skips_empty_and_log_only_and_caches_tail_growth"),
            ("表面尾增长走增量投影", "derive_messages_skips_empty_and_log_only_and_caches_tail_growth"),
            ("contentGeneration 变化触发整表重建", "replacement_bumps_generations_and_derive_rebuilds"),
            ("空 assistant 投影为 null", "empty_assistant_projects_to_no_message"),
            ("canonicalHeader 空 tools 省略", "canonical_header_omits_empty_tools_and_adapter_defaults"),  # Phase 19：原测试被 Phase 11 改造为写侧拒绝，改绑直测
            ("工具增删 developer 声明门控", "tool_changes_gate_the_developer_message"),  # 18f：driver 钉测取代 surface admission 钉测
            ("node-0 重写白名单", "node_zero_system_head_rejects_non_system_rewrite"),
            ("ptc-dispatch 子调用不进请求", "ptc_subcall_records_stay_out_of_derived_messages"),
            ("五角色与七种 ContentBlock 往返无损", "roles_and_blocks_round_trip"),
            ("文件名世代与头版本不一致报错", "filename_header_version_mismatch_refuses"),
            ("system/message turn 0 写侧即拒", "system_message_zero_coordinates_are_rejected"),
            ("developer/message step 0 写侧即拒", "developer_message_zero_coordinates_are_rejected"),
            ("正坐标 step 消息照常接受", "positive_coordinates_are_accepted"),
            ("非保护头上的 system/message 写侧即拒", "system_message_on_unprotected_head_is_rejected"),
            ("空 surface 首插 system/message 建保护头", "first_system_message_becomes_protected_head"),
            ("保护头经单节点重写转移", "protected_head_transfers_on_single_node_rewrite"),
            # Phase 22a：全量重生成后补录（此前为内联维护绑定，脚本图不全；
            # 18f 归属核对批 15 枚——approval 9+杂 6，来源 HEAD 对账）
            ("request/header reason 枚举", "request_header_round_trips"),
            ("replace-op 后源事件永久留存", "replace_shadowed_range_updates_nodes_and_both_generations"),
            ("in-history 增量追加", "capable_series_appends_changed_text"),
            ("世代更替走 first-node 归一化", "normalization_empties_tail_and_rewrites_head"),
            ("空渲染清空活跃尾部", "normalization_empties_tail_and_rewrites_head"),
            ("事件 approval/policy 触发", "set_approval_policy_appends_the_bare_override"),
            ("事件 approval/policy 表面归属", "approval_events_carry_the_log_only_role"),
            ("事件 approval/policy 回环", "approval_events_round_trip_on_disk"),
            ("事件 approval/asked 触发", "audit_pair_fields_match_dsh_verbatim"),
            ("事件 approval/asked 表面归属", "approval_events_carry_the_log_only_role"),
            ("事件 approval/asked 回环", "approval_events_round_trip_on_disk"),
            ("事件 approval/decided 触发", "audit_pair_fields_match_dsh_verbatim"),
            ("事件 approval/decided 表面归属", "approval_events_carry_the_log_only_role"),
            ("事件 approval/decided 回环", "approval_events_round_trip_on_disk"),
            ("tool schema 比较顺序敏感", "header_equals_pins_the_dsh_comparison"),
            # Phase 22b：ptc 子调用事件六枚（触发=fr-ptc lane 钉测/表面归属=fr-session
            # log-only 投影钉测/回环=fr-session 持久化重载钉测扩 ptc-dispatch-start）
            ("事件 tool/ptc-dispatch-start 触发", "queued_calls_start_in_order"),
            ("事件 tool/ptc-dispatch-start 表面归属", "ptc_subcall_records_stay_out_of_derived_messages"),
            ("事件 tool/ptc-dispatch-start 回环", "fork_seed_round_trips_with_the_inherited_cut"),
            ("事件 tool/ptc-dispatch 触发", "dispatch_log_error_falls_back"),
            ("事件 tool/ptc-dispatch 表面归属", "ptc_subcall_records_stay_out_of_derived_messages"),
            ("事件 tool/ptc-dispatch 回环", "fork_seed_round_trips_with_the_inherited_cut"),
            # REQ-FR-SESSION-23 projection cache: precise single-test bindings; the
            # turn/end durable write, created/disposed pair, hydration fallback and
            # cold-tail seeding stay pending until their exact tests land.
            ("turn/end 写 checkpoint", "turn_end_reaches_a_durable_checkpoint_record"),
            ("创建与销毁写 checkpoint", "created_and_disposed_mandatory_edges_write_through_the_worker"),
            ("hydration 播种与回退", "hydrate_seeds_a_matching_record_and_falls_back_on_malformed"),
            ("冷读从 checkpoint 补尾并回写", "hydrate_passes_the_seed_and_watermark_to_fold_units"),
            ("事件数阈值触发写", "worker_writes_on_the_count_and_interval_triggers_and_mandatory_edges"),
            ("时间间隔触发写", "worker_writes_on_the_count_and_interval_triggers_and_mandatory_edges"),
            ("写失败 fail-soft 自愈", "worker_contains_a_failed_write_and_self_heals"),
            ("身份不匹配丢弃记录", "hydrate_and_cold_seed_only_the_identity_matching_rows"),
            ("状态版本不匹配丢弃记录", "hydrate_seeds_push_rows_and_advances_fold_units"),
            ("listing 最低水位视图", "view_serves_only_version_matching_rows_at_the_lowest_watermark"),
            ("跨会话 checkpoint 隔离", "checkpoint_answers_per_session_rows_and_keeps_sessions_isolated"),
            # Phase 28b: the session-title family (decision 50). Scenario
            # provider 单槽注册 stays pending per the 2026-11-11 ruling: the dsh
            # closing window folds to zero width in the fr carrier (provider-gone
            # is a transport failure), so the "allowed once disposal starts"
            # clause has no observable state — revisit when a mid-run provider
            # replacement mechanism exists. Scenario sdk/acp 标题行禁用 bound
            # after the 2026-11-11 contract erratum (the Then now matches the dsh
            # sdk-app/acp-app truth: only the title-llm row disables). golden
            # 对拍含标题行 stays pending for the golden-regeneration slice.
            ("首条合格消息触发 fallback 标题", "first_eligible_message_appends_the_fallback_title"),
            ("归一化剥离控制序列并截断", "normalize_strips_controls_and_caps_bytes"),
            ("fallback 词数与字节双帽", "fallback_takes_leading_words_within_both_caps"),
            ("rename 钉住标题", "rename_pins_the_title_and_stops_scheduling"),
            ("rename 空归一化拒绝", "rename_refuses_an_empty_normalized_title"),
            ("refresh 解钉", "refresh_rederives_fallback_or_restarts_the_provider"),
            ("provider 启动双门", "provider_starts_only_on_a_later_matching_header"),
            ("fork 不触发", "forked_sessions_skip_provider_generation"),
            ("supersession 中止在途生成", "supersession_cancels_and_refuses_stale_results"),
            ("provider 结果校验拒绝畸形", "malformed_provider_results_are_refused"),
            ("持久化往返 fold 最新胜", "fold_title_takes_the_latest_event"),
            ("titleInput 有界聚合", "fold_title_input_stays_bounded"),
            ("字节上限在日志与派发之前抛", "execute_refuses_oversized_input_before_logging"),
            ("route 解析三级", "resolve_route_prefers_explicit_pair_then_logged_route"),
            ("provider/model 成对校验", "resolve_config_enforces_pairing_and_timeout_ceiling"),
            ("timeoutMs 上限", "resolve_config_enforces_pairing_and_timeout_ceiling"),
            ("先记录后派发", "execute_logs_the_record_before_dispatch"),
            ("迟到成功拒绝", "execute_refuses_a_late_success"),
            ("finish 分类", "execute_classifies_terminal_finishes"),
            ("first-prompt 解析七案", "title_output_parses_and_gates_the_model_reply"),
            ("first-prompt 只收 stop", "title_response_refuses_tool_calls_and_max_tokens"),
            ("first-prompt 系统提示逐字", "system_prompt_is_the_verbatim_five_lines"),
            ("装配默认双行启用", "session_title_rows_enable_on_headless_and_tui_bundles"),
            ("跨字段校验拒绝", "service_config_refuses_malformed_limits"),
            ("sdk/acp 标题行禁用", "sdk_acp_bundles_disable_only_the_title_llm_row"),
            # Bound with the golden regeneration (decision 50): the structural
            # comparison now includes the two title events, and the e2e mock
            # errors the auxiliary title request so the live log mirrors the dsh
            # snapshot shape (record logged, provider work cancelled).
            ("golden 对拍含标题行", "headless_session_log_matches_the_frozen_dsh_structure"),
            # Phase 7 (2026-11-19 review-leftover remediation): seq/offset
            # deserialization admission (foundation.md item 9). Multi-line Test
            # block (Package: fr-wire). The scenario's extra inline Test lines
            # (offset / envelope pin tests) stay inline per the CLAUDE.md rule;
            # this pair keeps the primary Filter durable across regeneration.
            ("seq 与偏移量的反序列化准入与非负安全整数一致", "session_seq_deserialize_admits_cap_and_rejects_beyond"),
            # Phase 36e legacy: the wire extra-passthrough scenario was added with
            # a multi-line Test block and never entered this map; registering it
            # now so regeneration restores its Filter too (gap found while wiring
            # the Phase 7 pair).
            ("已知事件 data 的新写入者字段逐类型往返保留", "every_known_data_struct_retains_a_newer_writers_fields"),
        ]

        # The 14 core types x 触发/表面归属/回环 map to their per-type pin test
        # (admission + dsh field set + both surface directions + disk round trip).
        CORE_TYPES = [
            "turn/start", "turn/end", "step/start", "step/end", "user/message",
            "developer/message", "system/message", "assistant/message",
            "assistant/attempt", "tool/call", "tool/result", "request/header",
            "request/context", "session/end-seed",
        ]
        for core in CORE_TYPES:
            per_type = core.replace("/", "_").replace("-", "_") + "_round_trips"
            PAIRS.append((f"事件 {core} 触发", per_type))
            PAIRS.append((f"事件 {core} 表面归属", per_type))
            PAIRS.append((f"事件 {core} 回环", per_type))


        # Authorised outgoing selectors: a pair may replace a binding only when the
        # current selector is listed here (the F1 matrix split and the F3/F9/F10
        # rebinds). Anything else bound refuses, so accidental overwrites stay loud.
        AUTHORISED_OUTGOING = {
            "every_core_event_type_admits_and_round_trips_with_its_surface_role",
            "replace_bounds_not_earlier_are_rejected",
            "header_shape_guard_covers_the_whole_table",
            "text_block_round_trips_with_verbatim_type_key",
            "republishing_an_existing_log_refuses_and_keeps_bytes_identical",
            # Phase 11 (de2fc27) repurposed this test from "fold last-wins and
            # canonicalize" to the write-side refusal of empty tools/defaults, so
            # the canonical-omission scenario moved to its own direct test.
            "request_header_fold_last_wins_and_canonicalizes",
        }

        # Withdrawals: bindings whose Then carries an unimplemented module half go
        # back to pending until the owning slice lands (F11/F13).
        # 18f 已把下列两枚有意改绑为真测（双腿组合测试/driver 工具门控钉测），
        # 原 WITHDRAW 项删除——保留会让重放把改绑撤回到 pending（本次事故根因）。
        WITHDRAW = [
        ]


        # Phase 30 (decision 51): the projections-split contract. The relay e2e
        # asserts all three clauses of the provide scenario (the cold-read leg
        # succeeding proves the inject declaration at runtime; the retired-band
        # refusal proves fr-session only serves persistence), so it legitimately
        # pins three scenarios (rule 6 verification entry: binding-audit 二十三).
        PROJECTIONS_SPEC = Path("specs/generated/task-req-fr-session-projections-requirement.spec.md")
        PROJECTIONS_PAIRS = [
            ("投影服务缝由独立激活 provide", "projections_relay_resolves_over_real_dylibs"),
            ("注册族 grant 落新激活", "projections_relay_resolves_over_real_dylibs"),
            ("sp 投影方法带退役", "projections_relay_resolves_over_real_dylibs"),
            ("relay 冷读走 persistence 读面", "state_of_relay_routes_the_cold_read_through_the_persistence_face"),
            ("bundle 行解析到投影工件", "headless_assembly_boots_real_dylibs"),
            # Phase 36c: the six-fold serial receipt is automated by the
            # projections_serial_streak e2e, which drives the already-built
            # acp_delegate binary serially and fails on any non-green run or
            # pump-lane/reentrancy failure signature.
            ("serial 反环连绿", "serial_streak_runs_acp_delegate_six_times_green"),
            ("checkpoint 从已折叠水位续读并只折新事件", "checkpoint_resumes_from_the_folded_watermark_and_only_folds_new_rows"),
            ("fold 请求只携 fromSeq 之后的行", "wire_fold_caller_sends_only_rows_past_from_seq"),
            ("state-of 复用覆盖 cell 并只请求尾部", "state_of_reuses_the_folded_cell_and_requests_only_the_tail"),
        ]


        def bind(spec: Path, pairs: list[tuple[str, str]]) -> int:
            lines = spec.read_text(encoding="utf-8").splitlines(keepends=True)
            bound = 0
            for title, new in pairs:
                hits = [i for i, line in enumerate(lines) if line.rstrip("\n") == f"Scenario: {title}"]
                if len(hits) != 1:
                    raise SystemExit(f"scenario title not unique: {title} ({len(hits)} hits)")
                index = hits[0] + 1
                if lines[index].rstrip("\n") == "  Test:":
                    # Multi-line Test block (Package:/Filter: shape): the selector
                    # lives on the Filter line two lines below (Package sits
                    # between the Test: line and the Filter: line).
                    filter_index = index + 2
                    if not lines[filter_index].startswith("    Filter: "):
                        raise SystemExit(f"no Filter line under multi-line Test block: {title}")
                    current = lines[filter_index].removeprefix("    Filter: ").strip()
                    if current == new:
                        continue
                    if current and not current.startswith("pending_req_fr_session"):
                        raise SystemExit(f"{title}: already bound to {current}, refusing to rebind")
                    lines[filter_index] = f"    Filter: {new}\n"
                    bound += 1
                    continue
                if not lines[index].startswith("  Test: "):
                    raise SystemExit(f"no Test line under: {title}")
                current = lines[index].removeprefix("  Test: ").strip()
                if current == new:
                    continue
                bound_to_real = not current.startswith("pending_req_fr_session")
                if bound_to_real and current not in AUTHORISED_OUTGOING:
                    raise SystemExit(f"{title}: already bound to {current}, refusing to rebind")
                lines[index] = f"  Test: {new}\n"
                bound += 1
            for title, pending in WITHDRAW:
                hits = [i for i, line in enumerate(lines) if line.rstrip("\n") == f"Scenario: {title}"]
                if len(hits) != 1:
                    raise SystemExit(f"scenario title not unique: {title} ({len(hits)} hits)")
                index = hits[0] + 1
                current = lines[index].removeprefix("  Test: ").strip()
                if current == pending:
                    continue
                if current.startswith("pending_req_"):
                    raise SystemExit(f"{title}: already pending ({current}), refusing to double-withdraw")
                lines[index] = f"  Test: {pending}\n"
                bound += 1
            spec.write_text("".join(lines), encoding="utf-8")
            return bound


        def main() -> None:
            session_bound = bind(SPEC, PAIRS)
            projections_bound = bind(PROJECTIONS_SPEC, PROJECTIONS_PAIRS)
            total = len(PAIRS) + len(WITHDRAW) + len(PROJECTIONS_PAIRS)
            print(f"applied {session_bound + projections_bound} changes ({total} total in map, rest already bound)")
        main()
        return 0
    finally:
        sys.argv = _saved_argv

def _cmd_bind_tui(argv):
    """Bind TUI and commands task-contract scenarios to test selectors."""
    import sys
    _saved_argv = sys.argv
    sys.argv = [sys.argv[0], *argv]
    try:
        """Bind the implemented M2 TUI and commands scenarios to real cargo test
        selectors (the M2 seven-step close-out; the binding discipline in
        doc/binding-audit.md section 7 applies unchanged).

        Idempotent: each pair verifies the selector before replacing it, so a
        `draft-specs` regeneration followed by this script re-applies the map.
        Scenarios whose behavior has no proving test stay pending_*.
        """

        import sys
        from pathlib import Path

        TUI = Path("specs/generated/task-req-fr-tui-tui.spec.md")
        COMMANDS = Path("specs/generated/task-req-fr-commands-requirement.spec.md")

        TUI_PAIRS = [
            ("事件 fold 进状态只读渲染", "event_fold_renders_only_from_the_event_sequence"),
            ("多事件源单循环汇聚", "ui_core_merges_every_source_through_the_loop_channels"),
            ("极矮终端按序降级", "short_terminal_degrades_in_order_without_panicking"),
            ("手动滚动暂停与恢复 auto-follow", "manual_scroll_pauses_and_resumes_auto_follow"),
            ("docked 卡不遮挡时间线", "docked_cards_do_not_cover_the_timeline"),
            ("footer 贪心打包", "footer_packs_segments_greedily_into_rows"),
            ("Ctrl+C 中断运行中会话", "ctrl_c_interrupts_while_running_and_double_tap_exits_idle"),
            ("idle 双击 Ctrl+C 退出", "double_ctrl_c_within_the_window_exits_and_expiry_rearms"),
            ("多行输入与整段粘贴", "multiline_keys_and_whole_paste"),
            ("Shift+Tab 循环权限模式", "shift_tab_cycles_through_the_three_presets"),
            ("上下方向翻 prompt 历史带 draft 保护", "up_and_down_browse_prompt_history"),
            ("PageUp PageDown 与滚轮滚动", "pageup_pagedown_page_by_five"),
            ("y a n 单键直判", "approval_y_a_n_are_single_key_decisions"),
            ("Esc 永远可退出审批 modal", "esc_and_ctrl_c_always_close_the_approval_modal"),
            ("超长命令全文标注", "long_approval_command_keeps_the_tail_visible"),
            ("数字直选与多选", "question_pages_space_and_review"),
            ("未闭合表格 holdback", "unclosed_table_is_held_back_until_closed"),
            ("NO_COLOR 降级", "no_color_mode_renders_without_any_foreground"),
            ("工具卡三态", "tool_card_renders_queued_running_and_settled_states"),
            ("TerminalGuard RAII 恢复", "terminal_guard_restores_every_mode_in_reverse_order"),
            ("CI 环境降级", "ci_and_non_tty_environments_degrade"),
            ("四搬运模块保留出处头注释", "ported_modules_keep_their_provenance_headers"),
            ("命令与文件补全 debounce", "completion_debounce_ranks_command_and_file_candidates"),
            ("Enter 发送与 ? 帮助", "enter_sends_and_question_mark_opens_help"),
            ("Ctrl+O T R 面板", "ctrl_o_t_r_toggle_the_three_panels"),
            ("kitty 协议探测降级", "kitty_probe_degrades_to_the_legacy_key_encoding"),
            ("不复刻 dsh pi-tui 交互形态", "dsh_pi_tui_controls_are_not_fr_acceptance"),
            ("键位 Enter", "enter_submits_the_input"),
            ("键位 Ctrl+Enter", "ctrl_enter_and_alt_enter_insert_newlines"),
            ("键位 Alt+Enter", "ctrl_enter_and_alt_enter_insert_newlines"),
            ("键位 Ctrl+J", "ctrl_j_inserts_a_newline"),
            ("键位 行尾反斜杠加 Enter", "trailing_backslash_enter_inserts_a_newline"),
            ("键位 Backspace", "backspace_and_delete_remove_characters"),
            ("键位 Delete", "backspace_and_delete_remove_characters"),
            ("键位 左方向", "left_and_right_move_the_caret"),
            ("键位 右方向", "left_and_right_move_the_caret"),
            ("键位 Home", "home_and_end_move_within_the_line"),
            ("键位 End", "home_and_end_move_within_the_line"),
            ("键位 Ctrl+A", "ctrl_a_and_e_move_the_caret"),
            ("键位 Ctrl+E", "ctrl_a_and_e_move_the_caret"),
            ("键位 Ctrl+U", "ctrl_u_clears_the_line"),
            ("键位 上方向", "up_and_down_browse_prompt_history"),
            ("键位 下方向", "up_and_down_browse_prompt_history"),
            ("键位 Ctrl+C", "ctrl_c_interrupts_or_arms_exit"),
            ("键位 Esc", "esc_interrupts_a_running_turn"),
            ("键位 PageUp", "pageup_pagedown_page_by_five"),
            ("键位 PageDown", "pageup_pagedown_page_by_five"),
            ("键位 Shift+Tab", "shift_tab_signals_the_preset_cycle"),
            ("键位 Ctrl+O", "ctrl_o_toggles_the_latest_tool"),
            ("键位 Ctrl+T", "ctrl_t_toggles_the_task_panel"),
            ("键位 Ctrl+R", "ctrl_r_toggles_the_subagent_panel"),
            ("键位 ?", "question_mark_toggles_help_on_empty_input"),
            ("键位 滚轮", "wheel_scrolls_one_row"),
            (
                "fr tui 启动 tui profile 并创建会话",
                "tmux_smoke_covers_approvals_questions_holdback_and_exit",
            ),
            ("fr tui --session-id 采纳持久会话", "adopt_session_preflight_rejections"),
            (
                "采纳会话的 resume 载荷携带当前配置路由",
                "adopt_session_resumes_with_the_configured_route",
            ),
            (
                "已认领预览行随 turn 终结消减",
                "claimed_preview_rows_clear_when_the_turn_ends_without_admission",
            ),
            ("fr tui --help 不启动 UI", "tui_help_prints_usage_and_exits_zero"),
            (
                "答案器端点注册与反注册",
                "setup_registers_and_teardown_unregisters_the_answerers",
            ),
            (
                "审批 ask 回 allowed-once 与 y/a/n 直判",
                "approval_answers_ride_the_endpoint_replies",
            ),
            (
                "a 的会话 allowlist 命中不再弹卡",
                "approval_subject_resolves_without_the_tool_card",
            ),
            (
                "问题 ask 回答案批与取消",
                "question_answers_and_cancellation_ride_the_endpoint_replies",
            ),
            ("plan-review intent 的 Approve 与拒绝", "plan_review_approve_and_reject"),
            ("命令执行经广播事件渲染", "command_results_render_once_from_the_done_event"),
            (
                "Enter 的 followup 与 steer 语义",
                "submit_targets_followup_when_idle_and_steer_when_running",
            ),
            ("非 TTY 明确报错", "tui_without_a_tty_fails_closed"),
            (
                "双击 Ctrl+C 退出与终端恢复",
                "tmux_smoke_covers_approvals_questions_holdback_and_exit",
            ),
            (
                "tmux 实机烟雾脚本",
                "tmux_smoke_covers_approvals_questions_holdback_and_exit",
            ),
            (
                "审批 ask 携带 command subject",
                "request_forwards_the_subject_to_the_answerer",
            ),
            ("失败 /details 不进入 commands 分支", "failed_details_stay_local"),
            (
                "裸 /model 打开可过滤模型选择器并标当前路由",
                "model_picker_offers_every_route_and_selects_the_current_one",
            ),
            (
                "/model <route> 切换当前模型路由",
                "select_model_applies_the_live_options_and_durable_pick",
            ),
            (
                "/model 选中声明 efforts 的模型后进入第二级 effort 选择器",
                "effort_picker_offers_declared_efforts_with_the_default_current",
            ),
            ("/status 输出只读诊断摘要", "status_notice_reports_the_authoritative_status_and_usage"),
            (
                "裸 /resume 打开可过滤会话选择器",
                "resume_picker_filters_subagents_and_titles_cold_rows_from_the_cache",
            ),
            (
                "/resume <id> 切换并处置旧会话",
                "switch_session_replays_the_target_before_disposing_the_current_one",
            ),
            (
                "/resume 选择器 Ctrl+V 预览候选会话",
                "session_preview_renders_the_selected_session_tail",
            ),
            (
                "选择器用键入过滤与 Enter 确认，无需输入 id",
                "a_picker_filters_and_confirms_without_typing_an_id",
            ),
            (
                "Esc 取消选择器且保留草稿",
                "esc_cancels_the_picker_and_keeps_the_draft",
            ),
            (
                "选择器覆盖层渲染标题、行、过滤行与按键提示",
                "the_picker_overlay_renders_rows_filter_and_hint",
            ),
            (
                "/schedule 无 id 的 delete/history 打开提醒选择器",
                "schedule_picker_offers_titles_instead_of_ids",
            ),
            (
                "/queue 无位置的 drop/steer 打开队列选择器",
                "queue_picker_carries_the_message_id_and_position",
            ),
            (
                "/queue edit 无位置时预填编辑行",
                "queue_edit_draft_prefills_the_command_with_the_selected_item",
            ),
            (
                "裸 /attach 打开文件浏览器并把选中文件写入草稿",
                "attach_picker_uses_the_attach_kind_and_title",
            ),
            (
                "裸 /fork 打开 checkpoint 选择器",
                "fork_picker_offers_the_end_and_each_user_prompt",
            ),
            (
                "裸 /files 打开可导航文件浏览器",
                "files_picker_browses_directories_and_opens_a_file_preview",
            ),
            ("/new 是 /clear 的本地别名", "session_commands_are_local_effects"),
            ("/rename <title> 重命名会话", "rename_updates_the_header_title"),
            (
                "/fork 建立 seeded 子会话并切换",
                "fork_creates_a_seeded_child_and_switches_to_it",
            ),
            ("采纳预检允许 seeded fork、拒绝 subagent", "adopt_session_preflight_rejections"),
            (
                "TUI 挂载 schedule 后 /schedule 管理提醒",
                "schedule_notice_lists_and_deletes_reminders",
            ),
            (
                "/queue 按位置删除、编辑或 steer 排队消息",
                "queue_notice_drops_edits_and_steers_by_position",
            ),
            (
                "@图片提及进入 image 内容块",
                "image_mentions_and_session_references_enter_the_user_content",
            ),
            (
                "@session 引用注入有界上下文",
                "image_mentions_and_session_references_enter_the_user_content",
            ),
            (
                "/pin 与 /archive 走 workspace 注册表",
                "pin_and_archive_call_the_workspace_registry",
            ),
            (
                "Shift+Tab 的权限循环读取 catalog",
                "permission_catalog_values_drive_the_shift_tab_cycle",
            ),
            ("footer 呈现 plan 与 goal 状态", "footer_shows_plan_and_goal_state"),
            (
                "/plan show 打开最近提交的计划",
                "the_latest_submitted_plan_wins_and_malformed_cards_are_ignored",
            ),
            (
                "plan-review 问题内 Ctrl+P 打开完整计划",
                "a_plan_review_question_opens_and_scrolls_the_full_plan_overlay",
            ),
            (
                "plan overlay 渲染 Markdown 且退化帧不 panic",
                "plan_overlay_renders_markdown_and_scrolls",
            ),
            (
                "Ctrl+R 子代理面板的打开/中断/发消息",
                "the_subagent_panel_opens_interrupts_and_composes_messages",
            ),
            (
                "子代理只读预览滚动且不切父会话",
                "a_child_preview_closes_and_scrolls_without_changing_the_session",
            ),
            (
                "子代理动作走真实服务面",
                "subagent_actions_open_preview_interrupt_and_send",
            ),
            (
                "子代理预览与消息编辑器渲染",
                "subagent_preview_and_message_overlays_render",
            ),
            (
                "/jobs 列出、预览并 kill 后台任务",
                "the_jobs_command_lists_previews_and_kills",
            ),
            (
                "jobs 面板的 Enter 与 k 键",
                "the_jobs_panel_opens_output_and_kills_without_the_input_line",
            ),
            (
                "jobs 面板与输出 overlay 渲染",
                "the_jobs_panel_and_output_preview_render",
            ),
            (
                "/files 列目录并预览文本",
                "the_files_command_lists_and_previews_text",
            ),
            ("文件预览滚动与关闭", "a_file_preview_scrolls_and_closes"),
            (
                "文件预览渲染与退化帧",
                "the_file_preview_renders_text_and_clips_degenerate_frames",
            ),
            ("turn 结束取消 pending 审批", "turn_end_cancels_pending_approval"),
            ("turn 结束取消 pending 提问", "turn_end_cancels_pending_question"),
            (
                "agent error 取消 pending 交互",
                "agent_error_cancels_pending_interactions",
            ),
            (
                "切会话取消 pending 交互",
                "session_switch_cancels_pending_interactions",
            ),
            (
                "ask lane 满时 fail-closed",
                "a_full_ask_lane_answers_the_fail_closed_delegate",
            ),
            ("/plugins 列出 profile 行", "plugins_picker_lists_the_profile_rows"),
            (
                "/mcp 列出当前会话 active server",
                "mcp_lists_active_servers_for_the_session",
            ),
            (
                "/config 列出 namespace 且不泄密",
                "config_picker_renders_namespaces_without_secrets",
            ),
            (
                "/key 掩码并写入 credential store",
                "key_prompt_masks_the_secret_and_writes_the_store",
            ),
            ("/key unset 删除引用", "key_unset_removes_the_reference"),
            ("/key 秘密不进历史", "key_never_records_the_secret"),
            (
                "/changes 打开最近 turn 摘要",
                "changes_summary_opens_the_latest_turn",
            ),
            (
                "/changes diff 查看选中文件",
                "changes_diff_opens_the_selected_file",
            ),
            (
                "/changes 无记录提示",
                "changes_without_a_marker_reports_no_changes",
            ),
            (
                "/terminal 列出 retained 会话",
                "terminal_picker_lists_retained_sessions",
            ),
            (
                "/terminal new 发送 create 文档",
                "terminal_new_sends_the_create_document",
            ),
            (
                "/terminal attach 折叠 snapshot",
                "terminal_attach_folds_the_snapshot",
            ),
            (
                "/terminal poll 追加输出与状态",
                "terminal_poll_appends_output_and_updates_state",
            ),
            (
                "/terminal 输入序列连续",
                "terminal_input_sequence_is_contiguous",
            ),
            (
                "/terminal overlay 独占按键与 Esc detach",
                "terminal_overlay_owns_keys_and_esc_detaches",
            ),
            ("输入布局与光标共享折行规则", "rows_and_caret_share_one_wrapping_rule"),
            ("硬换行与空行占行", "hard_newlines_and_empty_lines_occupy_rows"),
            ("宽字符与组合字符按显示宽度折行", "wide_and_combining_characters_wrap_by_display_width"),
            ("视觉行目标列映射到字素边界", "caret_for_row_lands_on_grapheme_boundaries"),
            ("退化宽度不越界", "degenerate_widths_stay_in_bounds"),
            ("输入渲染行与光标位置一致", "input_rows_and_caret_agree_with_the_rendered_buffer"),
            ("输入窗口跟随光标越过最大行数", "the_input_window_follows_the_caret_past_max_rows"),
            ("覆盖层抑制主输入光标并聚焦自身输入", "overlays_suppress_the_editor_caret_and_focus_their_own_input"),
            ("question Other 编辑显示光标", "question_other_editing_draws_its_caret"),
            ("信息面板滚动可达折行尾部", "info_panel_scroll_reaches_the_wrapped_tail"),
            ("粘贴路由到焦点输入并规范化换行", "paste_routes_to_the_focused_input_and_normalizes_newlines"),
            ("Shift+Enter 插入换行", "shift_enter_inserts_a_newline_instead_of_submitting"),
            ("视觉行上下移动保持粘性列", "vertical_moves_track_visual_rows_with_a_sticky_column"),
            ("上下方向仅视觉边界切历史", "up_and_down_only_switch_history_at_the_visual_edges"),
            ("Home End 使用视觉行", "home_and_end_use_the_visual_row"),
            ("左右与删除按字素边界", "left_right_and_delete_use_grapheme_boundaries"),
            ("词移动 kill yank 与 yank-pop", "word_moves_kills_yank_and_yank_pop"),
            ("撤销按词合并与重做", "undo_coalesces_words_and_redo_restores_them"),
            ("Ctrl+] 字符跳转", "ctrl_plus_bracket_jumps_to_the_typed_character"),
            ("secret prompt 光标编辑与提交清理", "secret_prompt_edits_at_its_caret_and_clears_on_submit"),
            ("subagent prompt 光标编辑与多行输入", "subagent_prompt_edits_at_its_caret_with_multiline_input"),
            ("approval PageUp/PageDown 滚动命令预览", "approval_page_keys_scroll_the_command_preview"),
            ("滚轮按指针命中覆盖层", "mouse_wheel_scrolls_the_overlay_under_the_pointer"),
            ("点击 picker 行经键路由确认", "clicking_a_picker_row_confirms_through_the_key_router"),
            ("点击 question 选项激活", "clicking_a_question_option_activates_it"),
            ("点击 approval 选项作答", "clicking_an_approval_option_answers_it"),
            ("点击输入放置光标", "clicking_the_input_places_the_caret"),
            ("question 滚动到长 detail 且翻页键移动", "question_scroll_reaches_long_detail_and_page_keys_move_it"),
            ("短终端 approval 保留选项可见", "short_approval_keeps_its_options_visible"),
            ("帮助覆盖层模态吞编辑键", "help_overlay_swallows_editing_keys_until_closed"),
            ("approval 滚动到命令头并标注尾部", "approval_scroll_reaches_the_command_head_and_labels_the_tail"),
            ("上滚活动行显示跟随提示", "scrolled_up_activity_row_shows_the_follow_hint"),
            ("CJK 安全截断与窄 header/footer", "cjk_safe_truncation_and_narrow_header_footer_stay_in_bounds"),
            ("窄停靠面板与子代理卡片按显示宽度裁剪", "narrow_docked_panels_and_delegation_card_clip_by_display_width"),
            ("同步输出包围帧更新", "frame_update_is_bracketed_by_the_sync_markers"),
            ("大段粘贴折叠为原子标记并在提交展开", "large_paste_folds_into_an_atomic_marker_and_expands_on_submit"),
            ("粘贴标记原子移动删除与撤销恢复", "paste_marker_moves_and_deletes_as_one_atom"),
            ("粘贴标记按完整单元折行与点击吸附", "paste_markers_stay_atomic_when_they_fit_and_snap_clicks"),
            ("picker 过滤行按光标编辑并接受粘贴", "picker_filter_edits_at_the_caret_and_accepts_paste"),
            ("窄 picker 过滤光标保持可见", "picker_filter_caret_stays_visible_in_a_narrow_overlay"),
            ("历史导航恢复草稿光标与粘贴状态", "history_navigation_restores_draft_caret_and_paste_state"),
            ("预览覆盖层显示滚动范围与百分比", "preview_overlays_show_scroll_range_and_percent"),
            ("终端覆盖层转发粘贴与按键且 Shift 滚动", "terminal_overlay_forwards_paste_and_keys_while_shift_scrolls"),
            ("终端输出默认跟随底部且回滚查看历史", "terminal_output_follows_the_bottom_and_scroll_back_shows_history"),
            ("普通路径 token 识别与排除 slash 命令", "path_tokens_cover_dot_tilde_and_plain_slash_paths"),
            ("普通路径补全列出点相对目录", "path_completion_lists_dot_relative_directories"),
            ("补全菜单翻页与普通路径应用", "completion_pages_navigate_and_path_tokens_apply"),
            ("补全覆盖层显示加载/空结果并截断长行", "completion_overlay_shows_status_and_truncates_long_rows"),
            ("行中反斜杠续行", "backslash_enter_continues_at_the_caret_in_the_middle_of_a_line"),
            ("空输入占位符与 token 高亮", "empty_input_shows_a_placeholder_and_highlights_tokens"),
            ("footer 右对齐模型并显示 context 总量", "footer_right_aligns_model_and_shows_context_totals"),
            ("活动行显示运行中工具与耗时", "activity_row_names_the_running_tool_and_elapsed_time"),
            ("工具卡提取参数摘要并显示展开提示", "tool_cards_summarize_arguments_and_show_expand_hints"),
            ("edit diff 显示文件头、行号与词级高亮", "edit_diff_shows_file_header_line_numbers_and_word_highlight"),
            ("用户消息折行缩进与背景行", "user_message_wraps_with_indented_background_rows"),
            ("双击退出等待态显示提示", "armed_exit_shows_a_second_ctrl_c_hint"),
            ("空闲 Ctrl+C/Esc 清草稿与空输入 Ctrl+D 退出", "idle_ctrl_c_and_esc_clear_a_draft_and_ctrl_d_exits_when_empty"),
            ("secret prompt Ctrl+R 显隐与提交重置", "secret_prompt_reveal_toggles_and_resets_on_submit"),
            ("reasoning 隐藏提示与 secret 提示渲染", "reasoning_hidden_hint_and_secret_prompt_reveal"),
            ("transcript 搜索大小写不敏感且有界", "search_matches_blocks_case_insensitively_and_caps_results"),
            ("搜索覆盖层编辑查询并选择匹配", "search_overlay_edits_query_and_selects_matches"),
            ("搜索覆盖层渲染匹配并跳转时间线", "search_overlay_renders_matches_and_reveals_timeline"),
            ("预览覆盖层居中卡片与滚动条", "preview_overlays_are_centered_cards_with_scrollbars"),
            ("主题解析与亮色调色板可读性", "themes_parse_and_light_palette_is_readable"),
            ("theme 配置解析默认与非法值", "theme_config_resolves_defaults_and_rejects_unknown_spellings"),
            ("setup 从 entryConfig 读取 theme", "setup_reads_theme_from_entry_config_section"),
            ("外部编辑器与复制最新 assistant 动作", "external_editor_and_copy_assistant_actions"),
            ("剪贴板 OSC 52 base64 编码", "base64_clipboard_encoding_matches_rfc4648"),
            ("任务面板显示计数与溢出摘要", "task_panel_shows_count_and_overflow_row"),
            ("终端鼠标转发 SGR 与补全菜单点击选择", "terminal_mouse_forwards_sgr_and_completion_rows_click_select"),
            ("Markdown 代码块高亮与链接 URL 展示", "markdown_highlights_code_and_shows_link_urls"),
            ("主屏与退出转录配置解析", "screen_and_exit_transcript_config_resolve_with_defaults"),
            ("纯文本退出转录包含对话块", "plain_transcript_contains_conversation_blocks"),
            ("Alt 上下跳转用户提示", "alt_up_down_jump_between_user_prompts"),
            ("footer 显示 git 分支与附件占位卡片", "footer_shows_git_branch_and_attachment_placeholders_become_cards"),
            ("终端 ANSI 光标定位与擦除渲染真屏幕", "ansi_cursor_positioning_and_erase_render_a_true_screen"),
            ("Ctrl+V 请求剪贴板图片粘贴", "ctrl_v_requests_clipboard_image_paste"),
            ("剪贴板临时图片插入绝对路径 mention", "clipboard_temp_image_inserts_an_absolute_mention"),
            ("键位配置解析与冲突保留首个", "keymap_parses_chords_and_keeps_first_on_conflict"),
            ("配置键位触发搜索与外部编辑器", "configured_keybinding_triggers_search_and_external_editor"),
            ("终端 resize 命令随尺寸变化递增序列", "resize_command_changes_dimensions_and_advances_sequence"),
            ("Ctrl+O 切换逐块 reasoning 可见性", "ctrl_o_toggles_per_block_reasoning_visibility"),
        ]

        COMMANDS_PAIRS = [
            ("正则与 rawInput 保真", "preserves_the_raw_remainder_verbatim"),
            ("重名与遮蔽", "registry_layers_shadow_and_refuse_duplicates"),
            ("run 与 done 配对", "run_and_done_pair_on_success_and_throw"),
            ("附件拒绝文案", "attachment_refusals_settle_after_the_run"),
            ("/goal 语法族", "goal_syntax_family_maps_every_branch"),
            ("/goal 附件规则", "goal_attachments_ride_exactly_one_followup"),
            ("/compact 全分支", "compact_branches_map_to_the_fixed_texts"),
            ("/feedback 与 /permission", "feedback_and_permission_map_the_service_replies"),
            ("/plan 文案族", "plan_command_maps_outcomes_and_steers_messages"),
            ("/help 未注册", "help_is_not_registered_and_non_command_lines_never_execute"),
            (
                "任务文本不触发命令分发",
                "help_is_not_registered_and_non_command_lines_never_execute",
            ),
            ("未命中保草稿", "command_results_render_once_from_the_done_event"),
            ("服务 list 描述符与排序", "service_list_returns_sorted_descriptors_without_handlers"),
            ("未命中不写日志", "admission_misses_write_nothing"),
            ("recordInput:false 省略 args", "record_input_false_omits_args_but_delivers_the_raw_input"),
            ("command/run 携带 source", "logs_a_paired_run_and_done_and_acknowledges_the_client"),
            ("commands/change 广播", "request_change_broadcast_is_one_per_registration"),
            ("command/executed 提交方 ack", "executed_ack_matches_the_done_settlement"),
            ("/feedback 成功文案无匿名行", "feedback_and_permission_map_the_service_replies"),
            ("/goal 经 goal 服务全分支", "goal_status_block_covers_every_phase"),
            ("/plan 控制器的 pending 与 narration", "plan_pending_and_narration"),
        ]


        def bind(spec: Path, pairs: list[tuple[str, str]]) -> int:
            text = spec.read_text(encoding="utf-8")
            bound = 0
            for title, selector in pairs:
                header = f"Scenario: {title}\n  Test: "
                start = text.find(header)
                if start < 0:
                    raise SystemExit(f"{spec}: scenario not found: {title}")
                value_start = start + len(header)
                value_end = text.find("\n", value_start)
                current = text[value_start:value_end]
                if current == selector:
                    bound += 1
                    continue
                if not current.startswith("pending_"):
                    raise SystemExit(
                        f"{spec}: scenario {title!r} carries an unexpected selector {current!r}"
                    )
                text = text[:value_start] + selector + text[value_end:]
                bound += 1
            spec.write_text(text, encoding="utf-8")
            return bound


        def main() -> None:
            tui = bind(TUI, TUI_PAIRS)
            commands = bind(COMMANDS, COMMANDS_PAIRS)
            sys.stdout.write(
                f"bound {tui} tui scenarios and {commands} commands scenarios\n"
            )
        main()
        return 0
    finally:
        sys.argv = _saved_argv

COMMANDS = {
    "import-drift": _cmd_import_drift,
    "draft-specs-drift": _cmd_draft_specs_drift,
    "bind-config": _cmd_bind_config,
    "bind-prompt": _cmd_bind_prompt,
    "bind-session": _cmd_bind_session,
    "bind-tui": _cmd_bind_tui,
    "refine-drafts": _cmd_refine_drafts,
}

def main() -> int:
    if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"):
        print(__doc__)
        return 0 if len(sys.argv) >= 2 else 2
    action = COMMANDS.get(sys.argv[1])
    if action is None:
        print(f"spec-tools: unknown command: {sys.argv[1]}", file=sys.stderr)
        return 2
    os.chdir(REPO_ROOT)
    result = action(sys.argv[2:])
    return int(result) if isinstance(result, int) else 0

if __name__ == "__main__":
    sys.exit(main())
