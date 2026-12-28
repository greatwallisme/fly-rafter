<p align="center">
  <img src="assets/fr.svg" alt="Fly Rafter logo" width="140" />
</p>

<h1 align="center">Fly Rafter</h1>

<p align="center">
  <strong>A Rust AI agent harness built as a plugin composition on the dougong kernel.</strong><br />
  中文文档：<a href="README.zh.md">README.zh.md</a>
</p>

Fly Rafter (飞椽, command `fr`) is a Rust AI agent harness built on the [dougong](https://crates.io/crates/dougong) composition kernel. Behavior and protocol are aligned 1:1 with [deepseek-harness](https://github.com/deepseek-ai/deepseek-harness) (dsh). Every component is a dougong plugin, including the agent loop; the host binary `fr` only performs declarative assembly, event pumping, and entry dispatch.

<p align="center">
  <img src="assets/tui_screenshot.png" alt="Fly Rafter TUI screenshot" width="100%" />
</p>

<p align="center">
  <img src="assets/web_screenshot.png" alt="Fly Rafter Web screenshot" width="100%" />
</p>

## Status

- **Milestones:** M1–M5 delivered — headless, TUI, ACP, SDK, and Web entries.
- **Workspace:** 83 crates — the `fr` host binary, 70 cdylib plugin crates, and 12 rlib support crates (Rust edition 2024, version 0.1.0).
- **Requirements:** `doc/prd.md` is the single source of truth (v1.3, 2026-12-17). Current scope includes SSH remote access, Claude Code/Codex hooks bridges, workflow, `create_worktree`, webhooks, and the terminal / persistent-shell / LSP tool families.
- **Catalog:** the generated catalog lists 46 model-facing tools in the headless composition across the five shipped profiles (`headless`, `tui`, `acp`, `sdk`, `web`).
- **Contracts:** requirements and task contracts follow the seven-step `agent-spec` workflow (`doc/requirements-intake.md` → `knowledge/requirements/` → `specs/generated/`).

## Development

**All development happens on the `develop` branch.** `master` is the verified release/milestone snapshot and must not receive daily development commits directly. The full development discipline (branching, quality gates, baseline rules, review checklist, CI) is defined in [`doc/develop.md`](doc/develop.md), with the commit checklist in [`doc/commit-template.txt`](doc/commit-template.txt).

```sh
git switch develop
git pull --ff-only github develop
# implement, verify, commit, then:
git push github develop
```

## Entry points

| Entry | Command | Description |
| --- | --- | --- |
| Headless | `fr headless` | Non-interactive runner with optional JSON output. |
| TUI | `fr tui` | Full-screen terminal UI with approvals, questions, pickers, and session management. |
| ACP | `fr acp` | ACP v1 JSON-RPC server over stdio. |
| SDK | `fr sdk` | JSON-RPC 2.0 SDK server over stdio. |
| Web | `fr --profile web` | Browser UI and HTTP/WebSocket server (defaults to `http://127.0.0.1:3080`). |

`fr <profile>` is shorthand for `fr --profile <profile>`. `fr dump-config` and `fr dump-config-schema` inspect the composed configuration without booting plugins.

## Features

- **Pluggable everywhere.** Every capability is a dougong plugin (services, listeners, events, and lifecycle); cross-plugin contracts are centralized in `fr-wire`, and the host stays a thin assembler + event pump + entry dispatcher.
- **Session log as the protocol.** Sessions use an append-only v4 JSONL log with optional zstd compression. Each model request is deterministically derived from the log and the derivation is byte-reproducible.
- **Providers and context management.** DeepSeek, OpenAI, and Anthropic adapters, retries, compaction, token metering, time context, and working-directory context.
- **Tools and integrations.** Shell (`bash`/`pwsh`), file read/write/edit, search, web fetch/search, MCP, subagents, plan/goal tools, schedules, jobs, terminals, persistent shell, LSP, worktree, attachments, and `present`.
- **Web UI.** React 18 + Vite 6 + TypeScript SPA under `web/`, served by `fr-web`. Includes session streaming over a WebSocket mux, settings, workspace/files, schedules, terminals, jobs, feedback, plugin inventory, token/cookie auth, trust fence, TLS, and fail-closed approvals.
- **Hooks and webhooks.** Claude Code and Codex hook bridges plus a GitHub webhook adapter ship as plugins.
- **Layered configuration.** `fr.patch.yml` layers compose built-in bundles, profiles, home patches, and `--patch` overlays; `.env` layering and `fr dump-config` / `fr dump-config-schema` support deployment inspection.
- **Fail-closed by default.** Missing or failing approval answerers resolve to `unavailable`; missing sandbox backends report `sandbox-unavailable`; unknown required session events are rejected.

## Architecture

- `crates/fr` — host binary: declarative assembly, event pump, and entry dispatch.
- Entry plugins — `fr-headless`, `fr-tui`, `fr-acp`, `fr-sdk`, `fr-web`.
- Core — `fr-agent-loop` (agent loop), `fr-session` and `fr-session-projections` (session v4 log and projections), `fr-system-prompt`, `fr-tools` / `fr-tools-builtin`, `fr-llm` and provider adapters.
- Contracts and configuration — `fr-wire` (cross-plugin service/event constants), `fr-config` (layered patches), `fr-schema` (configuration schema).
- Web stack — `fr-web` (HTTP/static/runtime), `fr-web-connection`, `fr-web-gateway`, `fr-web-api`, `fr-web-answerer`, and domain plugins such as `fr-settings`, `fr-workspace`, `fr-schedule`, and `fr-agent-preset`.
- Dependency direction: `fr` depends only on `fr-config` and entry plugins; domain crates never depend on entry crates; all plugin crates depend on dougong.

Each crate has an `AGENTS.md` local contract card (provide/inject/listen, key files, data flow, failure paths, tests); `web/AGENTS.md` covers the frontend, and root `AGENTS.md` covers repository-wide rules. `CLAUDE.md` files are compatibility pointers containing `@AGENTS.md`.

## Build and run

### Prerequisites

- Rust with the toolchain pinned in `rust-toolchain.toml` (edition 2024, plus `rustfmt` and `clippy`).
- A [deepseek-harness](https://github.com/deepseek-ai/deepseek-harness) checkout for `FR_DSH_SOURCE`. Prompt, tool-catalog, and CLI-help tests extract from it; the full test gate requires it.
- Node.js and npm for the Web frontend only.

### Build

```sh
export FR_DSH_SOURCE=/path/to/deepseek-harness

# Build all plugins and the host first: e2e tests load real cdylib artifacts.
cargo build --workspace

cargo run --bin fr -- --version
cargo run --bin fr -- headless --help
cargo run --bin fr -- tui
cargo run --bin fr -- --profile web
```

For release builds, build the whole workspace so plugin cdylibs are current:

```sh
cargo build --workspace --release
cargo run --bin fr --release -- --profile tui
```

Building only `cargo run --bin fr --release` rebuilds the host while leaving plugin artifacts stale or missing, which fails at load time with an ABI mismatch or a missing artifact.

### TUI full preset

`fr tui` ships a built-in `full` Agent preset that covers every managed tool (terminals, LSP, worktree, session query, persistent shells, workflow, cordis inspect, and the standard tool set). Start the TUI and run `/preset full` (the default remains `standard`). The TUI's `tui-presets` layer also mounts the worktree service/tool and the stdio LSP provider (default `rust-analyzer`, override with `FR_LSP_COMMAND`); the Claude Code/Codex hooks bridges and SSH remote execution stay disabled until their environment variables are set (`FR_HOOKS_CLAUDE_CONFIG`, `FR_HOOKS_CODEX_CONFIG`, `FR_SSH_HOST` + helper variables). To make `full` the default, merge [`example/patch/fr.patch.tui-full.example.yml`](example/patch/fr.patch.tui-full.example.yml) into `<FR_HOME>/fr.patch.yml` (the preset registry does not read `--patch` overlays).

### Web frontend

```sh
cd web
npm ci
npm run build        # emits web/dist
npm run typecheck    # tsc --noEmit
npm run test         # vitest run
```

`fr --profile web` serves the built frontend from `--dist`, then `FR_WEB_DIST`, then `web/dist`. See [`doc/web-serving-runbook.md`](doc/web-serving-runbook.md) for startup flags, TLS, port conflicts, and remote-access troubleshooting.

## Quality gates

Every change must start from `develop` and pass the local quality gate; `.github/workflows/quality.yml` mirrors the same `scripts/checks/check.sh` + `scripts/checks/check-web.sh` in CI on every push and pull request. Receipts are recorded in commit messages. See [`doc/develop.md`](doc/develop.md) for the mandatory development rules.

```sh
# Full gate: workspace build + fmt + clippy + tests + docs + agent-spec knowledge gates
FR_DSH_SOURCE=/path/to/deepseek-harness ./scripts/checks/check.sh

# Equivalent split commands
cargo build --workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
FR_DSH_SOURCE=/path/to/deepseek-harness cargo test --workspace
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps

# Web gates
./scripts/checks/check-web.sh       # npm ci -> tsc -> vitest -> vite build (single-instance flock)
./scripts/checks/check-web.sh --e2e   # Playwright end-to-end against a real fr --profile web host

# Structural gates (already invoked by check.sh; run individually for details)
python3 scripts/checks/check-size.py
python3 scripts/checks/check-deps.py
python3 scripts/checks/check_unwraps.py
```

Knowledge and contract gates:

```sh
agent-spec lint-knowledge --knowledge knowledge --gate
agent-spec requirements graph --knowledge knowledge --format json --gate
agent-spec requirements plan --knowledge knowledge --specs specs/generated --format json --gate
agent-spec lifecycle <spec> --code . --format json
```

Notes:

- Always build the workspace before running tests; e2e suites load real cdylib plugin artifacts.
- Some parallel workspace tests have known load-sensitive flakes; rerun failures in isolation and investigate your own changes first. Do not mask failures with `--test-threads=1` or relaxed assertions.
- `agent-spec guard` is run manually and triaged against the known queue; pre-commit hooks are intentionally not installed. Structural ratchets and baseline rules are mandatory — see [`doc/develop.md`](doc/develop.md).
- Long-running test suites should run as a single instance with full output saved under `/tmp`.

## Documentation

| Document | Purpose |
| --- | --- |
| [`doc/prd.md`](doc/prd.md) | Single source of truth for requirements, decisions, deviations, and scope exclusions. |
| [`doc/develop.md`](doc/develop.md) | Development discipline, structural ratchets, baseline rules, and review checklist. |
| [`doc/requirements-intake.md`](doc/requirements-intake.md) | KLL requirement intake source (imported into `knowledge/requirements/`). |
| [`doc/dsh-web-reference/`](doc/dsh-web-reference/) | Real-machine dsh web reference: screenshots, DOM snapshots, and the 102-item LEDGER. |
| [`doc/web-serving-runbook.md`](doc/web-serving-runbook.md) | Web startup, port, TLS, and remote-access operations guide. |
| [`doc/catalog/tool-catalog.md`](doc/catalog/tool-catalog.md) | Generated model-facing tool catalog. |
| [`doc/catalog/config-catalog.md`](doc/catalog/config-catalog.md) | Generated configuration catalog across the five profiles. |
| [`AGENTS.md`](AGENTS.md), `crates/*/AGENTS.md`, [`web/AGENTS.md`](web/AGENTS.md) | Repository and per-crate contract cards. |
| [`README.zh.md`](README.zh.md) | Chinese README (中文文档). |

## Scope and limitations

- CI (`.github/workflows/quality.yml`) mirrors the local `scripts/checks/check.sh` and `scripts/checks/check-web.sh` gates; local receipts remain mandatory before every push.
- Explicitly out of scope (PRD 19.1): voice input, Agent Teams, browser/computer-use automation tools, ralph, telemetry, HMR/plugin marketplace, Electron desktop, the experimental PTC Python backend, the Python SDK, session format migration from v0–v3, the claude-code/codex subagent delegation bridges, and auto-review dynamic hooks.
- Outside the TUI's `tui-presets` layer, several plugin rows remain dormant in the default profiles and are enabled through deployment patches: the LSP stdio provider, worktree tool, Claude Code/Codex hooks bridges, and webhooks. The MCP client row (and external ACP subagent providers) are user-inserted rather than composed by default.
- Version 0.1.0 is pre-1.0; protocol and configuration details are governed by `doc/prd.md`.

## License

MIT OR Apache-2.0 (see `Cargo.toml`).
