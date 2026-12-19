spec: task
name: "SSH 远程执行提供者族"
tags: [requirements, generated-draft, ssh, plugins, providers, protocol]
satisfies: [REQ-FR-SSH]
---

## Intent

dsh 以 `packages/ssh` 五包（`ssh`、`fs-ssh`、`sandbox-ssh`、`subprocess-ssh`、`ssh-helper-runtime`）提供 POSIX 远程执行面：宿主本地保留会话/模型/日志，远程主机经部署拥有的 OpenSSH 连接与已校验私有 helper 提供远端文件身份/原子变更、受管子进程/终端与 file-effect confinement。PRD 19.2 条 134 将该域纳入实现且要求行为与协议 1:1；fr 以 `fr-ssh`、`fr-ssh-helper-runtime`、`fr-fs-ssh`、`fr-sandbox-ssh`、`fr-subprocess-ssh` 五 crate 落地，并把跨 dylib / 单占服务槽 / 无 TLS-PSK 的结构差异登记于 19.2 条 141。

## Decisions

- Generated draft from KLL requirement artifact; human review must confirm boundaries and test selectors before implementation.
- fr-ssh MUST 提供 dsh `packages/ssh/ssh` 1:1 行为：cdylib 插件名/schema 键 `fr-ssh`，provide `ssh`，inject 空；Config kebab-case 键 `host`/`launch`（`kind: node-script|executable`，node-script 可带成对 `bootstrap-path`+`bootstrap-hash`）/`helper`/`helper-hash`/`workspace`/`request-timeout-ms`（默认 30000，1..=2147483647）/`max-frame-bytes`（默认 64MiB，上限 64MiB）/`max-pending`（默认 128，上限 128）/`lease-ms`（默认 30000，3000..=600000），启动前拒绝非法 host 别名（含 `-` 开头/空白/shell 元字符）、相对路径、非法 64 位小写 SHA-256 与越界值；launch 命令逐字 shell 单引号引用（node-script `'<node>' '--disable-sigusr1' '<helper>'`，executable `NODE_OPTIONS='--disable-sigusr1' '<helper>'`）；OpenSSH master argv 含 `-T -M -S <control> -o ControlPersist=no -o BatchMode=yes -o StrictHostKeyChecking=yes -o ForwardAgent=no -o ClearAllForwardings=yes -o ServerAliveInterval=10 -o ServerAliveCountMax=3 <host> <remote-command>`；握手请求 `{protocol:2,workspace,leaseMs,bootstrapPath?}` 后校验 protocol/hash/kind/bootstrapHash 失配文案（digest differs/launch kind/Invalid）；`ptcLaunch` executable→`{kind:"embedded",executable}`，node-script 缺 verified bootstrap 报 `SSH PTC requires a verified bootstrapPath and bootstrapHash`；心跳按 leaseMs/3 只保留单个在途请求且与普通请求分容量；请求含 4 字节大端长度+JSON 帧、50 类容量、取消/超时`SSH operation cancelled; a completed remote mutation is not rolled back`、EOF/断连 unknown-outcome、非法帧长与写队列上限逐字拒绝；服务方法 0 describe/1 hello/2 ptcLaunch/3 requestStart/4 requestPoll/5 requestCancel/6 streamAddress/7 streamRelease，处理器不在自身实例锁内等待远端；流 capability 由认证管理 RPC 独占下发，经 capability 派生 HKDF-SHA256 双方随机数 HMAC 握手 + AES-256-GCM 认证记录承载逐流认证与双向半关闭（原始字节约不能进记录层、错误 capability 失败但不影响后续合法连接）。
- fr-ssh-helper-runtime MUST 提供 `fr-ssh-helper` 可执行体与 rlib 工作面（dsh `ssh-helper-runtime` + `helper.ts`/`helper-processes.ts` 行为）：严格首请求 `hello`（二次报 already completed，未初始化/关闭报 not accepting；校验 protocol 2/绝对 workspace/leaseMs 3000..=600000；executable 拒绝外部 bootstrap 报 `embedded PTC bootstrap`；返回 hello 的 hash/kind/platform/nodeVersion/executable/root/workspace/bootstrapHash，workspace 规范化而进程 cwd 不变）；租约过期与 SIGTERM/SIGHUP/SIGINT/EOF 触发幂等清理（关闭 128 text stream、终止受管进程、删除 root 与进程目录）；文件面 `fs.resolve/lstat/stat/list/readText/stream/next/streamClose/readBytes/readRange/write/edit` 与 fr 扩展 `fs.mkdir`，whole-text/单窗口 8MiB 帽（FS_TOO_LARGE）、最多 128 text stream（`SSH text stream limit reached`）、pull 流在子线程迭代并按取消关闭、严格 target/timeline/policy schema、写/编辑按每调用 policy fence 并保留 13 码 FsError；进程面 `process.prepare/start/done/wait/terminate` 与 `terminal.environment/write/resize/inspect/activity/signal`，容量 128（`SSH process capacity unavailable`）、每进程 0700 目录与 0600 Unix socket、每流 256-bit capability、start 仅接受一次（`SSH process launch was already requested`/未知过期 `Unknown or expired SSH process handle`）、`stdio.control:"pipe"` 拒绝 `Remote subprocess provider did not establish fd 7`、collect 通过每流 socket 发 `snapshot` RPC `{tail:base64,totalBytes}` 并以 done 的最终快照/spills 为准、pipe/inherit 原始字节流与 stdin 流、fallback 清理聚合失败 `SSH remote process cleanup failed`；sandbox 面拒绝 `danger-full-access`（`does not need`）并返回 enforcement/denialSignatures/runnerFailureRules；executable 面相对路径含 `relative`、缺失报 code `SUBPROCESS_EXECUTABLE_NOT_FOUND` 并保留消息；terminal.environment 返回 `{platform:"posix",defaultShell?}`。
- fr-fs-ssh MUST 是 dougong 插件（插件名/schema 键 `fr-fs-ssh`，provide `fs-ssh`，inject `ssh`，配置空对象；setup grant `builtin-tools` 调 `fs-ssh`）：服务方法 0 describe/1 resolve/2 stat/3 lstat/4 readText/5 streamOpen/6 streamNext/7 streamClose/8 readBytes/9 readByteRange/10 listDir/11 writeText/12 editText/13 mkdir/14 watch；把 fr FsTarget（snake_case）/sandbox policy（snake workspace_root）/kebab-case 写 intent 与编辑请求转为 helper dsh camelCase schema，并把 helper 的 type camelCase 往返映射为 fr FsKind/PathKind 与 FsTarget；13 码 FsError 经结构化错误 code 无损往返（未知码降级 FS_IO_ERROR）；watch 不发 RPC，直接拒绝 `Filesystem watching is not supported by this provider.`；streamText 以 open/next/close 拉取并跳过空非终止块、结束不额外 close；写入/编辑缺失 policy 时由本地 standing-policy 解析后随调用发送。
- fr-sandbox-ssh MUST 是 dougong 插件（插件名/schema 键 `fr-sandbox-ssh`，provide `sandbox-ssh`，inject `ssh`，配置空对象；setup grant `sandbox-policy` 调 `sandbox-ssh`）：服务方法 0 describe/1 confine；把 fr SandboxPolicy（snake workspace_root/session_id）转为 helper camelCase policy 并调用 `sandbox {argv,policy}`；校验 facts（argv 非空、enforcement full|partial、规则 fatalSignatures 非空）并映射 `leading_line_only = allowed_exit_codes.is_none()`；任何 helper 失败或畸形 facts 由 fr-sandbox 调用方 fail-closed 为 `SANDBOX_UNAVAILABLE: ` 前缀，无本地回退/重试；fr-sandbox 行新增 kebab-case 键 `backend: local|ssh`（默认 local）并只在 ssh 时经 `sandbox-ssh` 转发 CONFINE（DESCRIBE 仍本地面）。
- fr-subprocess-ssh MUST 是 dougong 插件（插件名/schema 键 `fr-subprocess-ssh`，provide `subprocess-ssh`，inject `ssh`，配置空对象；setup grant `shell` 调 `subprocess-ssh`）：服务方法 0 describe/1 spawn/2 read/3 wait/4 terminate/5 resolveExecutable/6 write/7 closeStdin/8 waitOutput/9 dispose/10 hostExit 与 terminal 段 100 environment/101 spawn/102 write/103 resize/104 inspect/105 activity/106 signal/107 terminate/108 done/109 read；spawn 按 fr WireSpawnSpec 形（stdio stdin ignore/data/stream、stdout/stderr inherit|collect{max_bytes,spill}、env map null tombstone、grace_ms）转 helper dsh spawn schema，准备/连接/启动失败释放 forwarding token；collect 通道以 snapshot RPC 更新带 base/total 的本地镜像，拒绝非法坐标 `SSH helper returned invalid collected output coordinates` 与回退 `SSH helper rewound collected output`，done 缺失/多余 collected 报 `SSH helper returned mismatched output collection modes`，read 保留绝对字节偏移与 UTF-8 替换解码，wait 超时切片、waitOutput 有界等增长、terminate 幂等且完成后不重复发送、dispose 释放 token、hostExit 尽力终止全部；stdin 流在 spawn 返回后经通道排队写入并关闭、非流 handle 写入拒绝 `subprocess handle has no streamed stdin`；terminal 方法覆盖 spawn 参数校验/PTY 输出保留 4MiB 尾/写入/调整/查询/信号/终止/结果等待/读取；resolveExecutable 透传 SUBPROCESS_EXECUTABLE_NOT_FOUND 码；fr-shell 行新增 kebab-case 键 `execution-backend: local|ssh`（默认 local），ssh 时 subprocess 服务 1–10 转发 `subprocess-ssh`，bash/pwsh SandboxExecutor 经 ManagedProcess/OutputSource 与远程 spawn 镜像执行（保留命令/超时/取消/沙箱分类语义），连接丢失/清理失败 fail-closed 而非静默重试。
- 装配、schema、目录与文档 MUST：fr-wire `services` 增 `ssh`/`fs_ssh`/`subprocess_ssh`/`sandbox_ssh` 服务名与方法常量，fr-schema 增 `fr-ssh` 完整行（launch union 与全部约束/默认值）、三提供者空对象行，并为 `fr-tools-builtin` 增 `fs-backend: local|ssh`、`fr-shell` 增 `execution-backend: local|ssh`、`fr-sandbox` 增 `backend: local|ssh`（默认均 local）；fr-tools-builtin 的 FsDomain 经 `RemoteFs` trait + WireRemoteFs 接入 `fs-ssh`（远端起 `processPathFromHostPath` 返回 null，fs 面 1016 mkdir 纳入 dispatch 与 describe），fr-shell 增 `ShellService::new_with_remote` 与 `remote.rs` 镜像，fr-sandbox 经 `sandbox-ssh` 转发 CONFINE；五入口 shipped 默认 bundle 不加载 SSH 行（经部署补丁插入并按 grant 目标已提交顺序摆放）；fr-ssh/helper/三提供者 crate 以 `plugin` feature 隔离 DSO 导出符号以便单进程多 rlib 链接；PRD 19.2 条 141 登记全部结构偏差（流认证替代 TLS-PSK、无 fd7 control、同步 spawn 语义、内部 provider 服务面、fr 本地 helper 实现与无嵌入 PTC、并发简化；fr-shell 终端后端已由 2026-12-19 决策 145 切换）；工具/配置目录与各 crate AGENTS 卡随生成器与切片更新。
- fr-shell 远端终端后端（REQ-FR-SSH-7，2026-12-19 决策 145）：`execution-backend: ssh` 且 mount_terminal 时注册 `RemoteTerminalBackend`（经 `subprocess-ssh` terminal 100–109）；`LocalPtySession` 经 `TerminalSessionHandle` 统一本地/远端句柄；`RemoteTerminalHandle` monitor 轮询 done/read 并由 reader 喂 pump，write/resize/inspect/signal/terminate 透传远端方法；复用 `confined_argv`/`child_environment`/`startup_session`。

## Boundaries

### Allowed Changes
- crates/fr-ssh/**
- crates/fr-ssh-helper-runtime/**
- crates/fr-fs-ssh/**
- crates/fr-subprocess-ssh/**
- crates/fr-sandbox-ssh/**
- crates/fr-shell/**
- crates/fr-tools-builtin/**
- crates/fr-sandbox/**
- crates/fr-wire/src/services.rs
- crates/fr-schema/**
- crates/fr/tests/**
- Cargo.toml
- Cargo.lock
- scripts/**
- doc/**

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 任何领域 crate 不得依赖入口 crate（fr-headless/fr-tui/fr-acp/fr-sdk）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目

## Completion Criteria

Scenario: 配置校验与默认值
  Test:
    Package: fr-ssh
    Filter: config_defaults_parse_and_validate_bounds
  假设 最小合法 ssh 配置与各类非法 host/哈希/路径/上下界值
  当 解析 Config
  那么 合法值落入默认 request-timeout-ms=30000、max-frame-bytes=64MiB、max-pending=128、lease-ms=30000，非法值全部拒绝

Scenario: node-script bootstrap 配对
  Test:
    Package: fr-ssh
    Filter: node_script_launch_requires_paired_bootstrap_identity
  假设 node-script launch 只给 bootstrap-path、同时给路径与哈希、相对 node 或未知键
  当 解析 Config
  那么 缺配对与未知键拒绝并提示 paired/字段名，成对合法值与哈希通过

Scenario: 远端 launch 与 master argv 引用
  Test:
    Package: fr-ssh
    Filter: launch_command_and_ssh_args_quote_remote_artifacts
  假设 node-script 路径含空格与单引号
  当 构造 launch 命令与 ssh master argv
  那么 路径逐字单引号转义且 argv 含 BatchMode/StrictHostKeyChecking/ForwardAgent/ClearAllForwardings 与末尾 launch 命令

Scenario: capability 流水线认证
  Test:
    Package: fr-ssh
    Filter: authenticated_stream_roundtrips_and_rejects_wrong_capability
  假设 服务端监听并以 capability A 握手，客户端分别以错误 capability 与 A 连接
  当 执行双方握手与加密回声
  那么 错误 capability 失败后合法连接仍成功、双向记录加密往返一致

Scenario: 原始未认证字节拒绝
  Test:
    Package: fr-ssh
    Filter: raw_unauthenticated_bytes_never_pass_authentication
  假设 客户端向数据 socket 发送 forged JSON 请求帧后关闭
  当 服务端执行 capability 握手
  那么 握手拒绝且不会把原始字节当作 helper RPC 处理

Scenario: 协议帧往返
  Test:
    Package: fr-ssh
    Filter: request_result_error_and_cancel_frames_roundtrip
  假设 客户端与服务端 RpcPeer 带 echo/fail handler
  当 发送 request 帧并接收 result/error 帧
  那么 正常载荷往返、远程错误保留 code 与 message

Scenario: 非法帧长与断开关闭待决调用
  Test:
    Package: fr-ssh
    Filter: peer_closes_on_invalid_frame_and_clean_eof
  假设 对端写入零长度帧头，或在对端干净 EOF 后再次请求
  当 客户端 peer 读取帧与发起新调用
  那么 首次以 invalid frame length 关闭、EOF 以 disconnected/outcome 文案关闭且后续调用立即失败

Scenario: ssh 插件描述符
  Test:
    Package: fr-ssh
    Filter: descriptor_declares_the_ssh_service
  假设 静态 DESCRIPTOR
  当 解析 JSON
  那么 插件名 fr-ssh、provide 仅 ssh、inject 空

Scenario: helper 直连握手与 PTC 形状
  Test:
    Package: fr-ssh-helper-runtime
    Filter: direct_helper_handshake_verifies_identity_and_ptc_launch
  假设 以真实 fr-ssh-helper 可执行体直连并传入匹配的 helper-hash 与 workspace
  当 连接完成 hello 校验并调用 ptcLaunch 与未知操作
  那么 hello kind=executable/protocol=2、workspace 规范化、ptcLaunch 为 embedded，未知操作拒绝 Unknown SSH helper operation

Scenario: 远程文件操作与策略围栏
  Test:
    Package: fr-ssh-helper-runtime
    Filter: fs_provider_guards_mutations_and_streams_remote_files
  假设 helper 已握手且工作区可写
  当 通过 fr-fs-ssh 执行 resolve/write/read/range/edit/list/stream/mkdir 与陈旧版本/read-only 写入
  那么 写编辑返回版本与 before/after、reads/range/stream 精确、陈旧与 read-only 分别带 FS_STALE_VERSION/FS_SANDBOX_DENIED 码、mkdir 创建目录

Scenario: 远程进程收集与流式 stdin
  Test:
    Package: fr-ssh-helper-runtime
    Filter: subprocess_provider_collects_streams_stdin_and_cancel
  假设 通过 fr-subprocess-ssh 启动 printf 普通进程、cat 流式 stdin 进程与 sleep 长进程
  当 读取 stdout/stderr、写入关闭 stdin、解析 sh、终止 sleep
  那么 collect 输出与退出码精确、stdin 回声完整、resolveExecutable 返回 sh 路径且缺失命令报 SUBPROCESS_EXECUTABLE_NOT_FOUND、terminate 使 sleep 结算

Scenario: 远端终端环境与 PTY
  Test:
    Package: fr-ssh-helper-runtime
    Filter: terminal_provider_runs_remote_pty_and_environment
  假设 通过 fr-subprocess-ssh 查询 terminal.environment 并尝试分配 PTY shell
  当 查询环境、调整尺寸、写入 exit 命令并等待结果（若宿主禁止 openpty 则按权限拒绝跳过 PTY 细节）
  那么 environment.platform=posix，PTY 可用时 exit_code=0 且输出含命令回显

Scenario: 远程 sandbox 查询
  Test:
    Package: fr-ssh-helper-runtime
    Filter: sandbox_provider_returns_facts_or_fails_closed
  假设 通过 fr-sandbox-ssh 对 danger-full-access 与 read-only policy 请求 confine
  当 helper 调用本地沙箱 provider
  那么 danger-full-access 报 does not need，read-only 返回合法 argv/enforcement/runner_failure_rules 或不可用错误

Scenario: fs-ssh 插件描述符
  Test:
    Package: fr-fs-ssh
    Filter: descriptor_declares_the_provider_and_ssh_dependency
  假设 静态 fr-fs-ssh DESCRIPTOR
  当 解析 JSON
  那么 插件名 fr-fs-ssh、provide fs-ssh、inject ssh

Scenario: sandbox-ssh 插件描述符
  Test:
    Package: fr-sandbox-ssh
    Filter: descriptor_declares_the_provider_and_ssh_dependency
  假设 静态 fr-sandbox-ssh DESCRIPTOR
  当 解析 JSON
  那么 插件名 fr-sandbox-ssh、provide sandbox-ssh、inject ssh

Scenario: subprocess-ssh 插件描述符
  Test:
    Package: fr-subprocess-ssh
    Filter: descriptor_declares_the_provider_and_ssh_dependency
  假设 静态 fr-subprocess-ssh DESCRIPTOR
  当 解析 JSON
  那么 插件名 fr-subprocess-ssh、provide subprocess-ssh、inject ssh

Scenario: execution-backend ssh 驱动远端 PTY
  Test:
    Package: fr-shell
    Filter: remote_backend_spawns_and_closes_over_the_subprocess_terminal_face
  假设 fake subprocess-ssh 应答 terminal_spawn(handle,pid=4242)/read(提示符)/inspect(processGroupId=4242)/write/resize/signal/terminate/done；DangerPolicy
  当 fr-shell RemoteTerminalBackend spawn 后 write_input、signal SIGINT、read 与 close
  那么 spawn 载荷 argv=[/bin/bash,...]/cwd/terminal_type=dumb/env 含 FR_SESSION_ID 与 FR_PTY_SESSION_ID；写入与信号各命中 terminal_write/terminal_signal；读回提示符；close 命中 terminal_terminate 并完成

## Questions

- Source trace: doc/prd.md 19.2 条 134、141, dsh packages/ssh/{ssh,fs-ssh,sandbox-ssh,subprocess-ssh,ssh-helper-runtime}/src/*.ts 与 docs/subsystems/ssh.md, fr carrier extensions: crates/fr-wire/src/services.rs、crates/fr-schema/src/registry.rs、crates/fr-tools-builtin/src/{fs_domain,plugin_shell}.rs、crates/fr-shell/src/{executors,remote,service,plugin_shell}.rs、crates/fr-sandbox/src/plugin_shell.rs, confidence: high（行为与错误文案对齐；结构性偏差登记 19.2 条 141）
