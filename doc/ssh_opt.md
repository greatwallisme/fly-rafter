# SSH 远程执行优化记录（问题清单与需求草案）

日期：2026-12-20  
状态：问题与需求记录（尚未实现；实现前需按 PRD 19.2 / 合约流补充正式需求与偏差登记）

本文记录当前 SSH 远程执行（PRD 19.2 条 134/141/145/146）在使用中发现的问题，以及用户明确提出的后续要求。当前实现的事实基线：

- `crates/fr-ssh/`：`fr-ssh` 插件与共享 SSH 客户端/协议代码；
- `crates/fr-ssh-helper-runtime/`：远端 `fr-ssh-helper` 可执行体；
- `crates/fr-fs-ssh/`、`crates/fr-subprocess-ssh/`、`crates/fr-sandbox-ssh/`：三个远端 provider；
- `crates/fr-tools-builtin/`、`crates/fr-shell/`、`crates/fr-sandbox/`：通过 `fs-backend` / `execution-backend` / `backend` 切换到远端；
- `crates/fr-config/src/bundles/tui/presets.yml`：TUI `tui-presets` 层通过 `FR_SSH_*` 环境变量启用单台 SSH；
- `crates/fr-credentials/`、`crates/fr-credentials-local/`：现有凭证服务与 `.credentials.yaml` 文件存储。

> **2026-12-20 用户回复后的理解校正（重要）**  
> 本文初稿把 SSH 理解成「会话级全局后端切换 + 会话绑定一台远端」，与用户意图有出入。按用户回复修正后的核心语义是：
>
> 1. **SSH 对 fr 来说是一个工具**：连接哪一台远端、执行什么命令（以及相关参数）都是**工具参数**；同一个会话可以按每次调用选择不同远端，不需要把整个会话锁定到某台主机。
> 2. **多远端是工具参数级路由**：远端主机注册表 + 工具调用时传 `host` 等参数；多个远端连接可并存，不要求会话创建时固定主机。
> 3. **认证支持证书、密码、helper hash**；密码不是明文，必须预先存入**加密 vault**；helper hash 用于校验远端 helper 运行时完整性。
> 4. **不使用系统 OpenSSH**：选择纯 Rust SSH 库实现客户端；KEX/主机密钥/加密算法以所选库支持为准；同时支持 **Windows 客户端**。
> 5. **helper 自动上传**：远端没有 `fr-ssh-helper` 时自动探测并上传；sandbox runner 也按需一并上传（用户回复「需要」）。
> 6. **helper 流改为 SSH channel 多路复用**（不采用本地 Unix socket + streamlocal 转发，用户回复「后者」）。
> 7. **需要自动重连**（用户回复「需要」）。
> 8. **TUI 在使用 SSH 时自动弹出窗口**，显示远程 SSH 操作（包括主机、命令、输出/状态等）。
> 9. **不保留旧兼容面**：不保留 `FR_SSH_*` 单主机 env 与 `launch.kind: node-script` 兼容；不需要保留系统 OpenSSH 的使用路径。

---

## 一、当前实现事实（问题判断依据）

1. **单远端、单连接**
   - `fr-ssh` 的配置结构只有单个 `host` / `helper` / `helper-hash` / `workspace`；
   - 服务名 `ssh` 为单实例服务，`fs-ssh` / `subprocess-ssh` / `sandbox-ssh` 都消费同一个 `ssh` 服务；
   - `tui-presets` 只读取一组 `FR_SSH_HOST` / `FR_SSH_HELPER` / `FR_SSH_HELPER_HASH` / `FR_SSH_WORKSPACE`。

2. **依赖系统 OpenSSH**
   - `fr-ssh` 通过 `Command::new("ssh")` 启动系统 `ssh`，并为每条流用 `ssh -O forward/cancel -L local:remote` 走 OpenSSH master 的控制通道；
   - OpenSSH 参数固定包含 `BatchMode=yes`、`StrictHostKeyChecking=yes`、`ForwardAgent=no`、`ClearAllForwardings=yes` 等；
   - 无 OpenSSH 的系统（精简容器、部分 Windows/非 POSIX 环境等）直接无法使用；当前客户端还要求 POSIX 主机。

3. **认证完全外置给 OpenSSH**
   - fr 不管理私钥、密码、SSH 证书或 known_hosts；
   - 因为 `BatchMode=yes` + `-T`，密码、OTP、私钥口令等交互式认证无法使用；
   - 只接受已配置好的公钥/agent/SSH 证书等非交互方式；
   - `helper-hash` 只校验远端 `fr-ssh-helper` 二进制摘要，不参与 SSH 用户认证。

4. **helper 需要人工预部署**
   - 远端必须事先存在绝对路径的 `fr-ssh-helper`，并手工计算/填入 `helper-hash`；
   - 没有探测远端是否已有 helper、按远端架构自动上传、版本升级、失败回滚等能力。

5. **路径语义没有本地/远端映射**
   - 会话 cwd、sandbox `workspace_root`、工具相对路径会直接交给远端 helper；
   - 本地与远端目录绝对路径不同时会解析到错误路径或不存在路径；
   - 远端起文件操作时 `processPathFromHostPath` 返回 unavailable。

6. **TUI 可观察性很弱**
   - 工具卡仍按本地工具展示，无 SSH/主机名标识；
   - header/footer/`/status` 没有远端主机、连接状态、认证方式、helper 信息；
   - `/plugins` 只列 profile/home patch 行，内置 `tui-presets` 的 `ssh-runtime` 等 bundle 行不可见；
   - 启动/握手失败告警被 TUI 重定向到 `$FR_HOME/logs/tui-*.log`，运行期断连只表现为工具错误；
   - 没有连接断开/重连状态提示。

7. **连接可靠性有限**
   - 当前连接明确为非重连会话：连接丢失后活动操作全部失效，需要重启会话/进程恢复；
   - 远端 helper 依赖心跳租约（`lease-ms`）清理，但没有自动重连、状态恢复或人工重试入口。

8. **远端沙箱依赖额外运行环境**
   - 默认 `workspace-write` / `read-only` 在远端调用本地 sandbox backend；
   - 远端需要 `bwrap` 或与 helper 同目录的 `fr-landlock-run`（macOS 为 `sandbox-exec`），否则报 `sandbox-unavailable`；
   - helper 上传方案需要一并考虑 runner 的分发与平台探测。

9. **其他当前可见问题**
   - 单连接无主机级隔离/多主机并发；
   - 当前交互模型是「全局 backend 开关 + 会话级单主机」，不是用户要求的「SSH 工具参数里指定主机和命令」；工具面与连接生命周期耦合过重；
   - `ssh` 依赖远程 shell 解析 launch 命令；路径 quote 已有处理，但错误诊断偏薄；
   - 远端文件 watch 不支持（`Filesystem watching is not supported by this provider.`）；
   - 没有远端主机信任管理 UI/CLI（只能手工维护 known_hosts）；
   - 远端 helper 与 dsh Node helper 协议/认证不互通（自定义流认证替代 TLS-PSK）；
   - 现有 `fr-credentials-local` 的 `.credentials.yaml` 只是 0600 权限的明文 YAML，**不是加密 vault**，不能直接用于保存 SSH 密码；
   - Windows 客户端不可用：`ensure_posix_client` 拒绝非 POSIX 客户端，且流依赖本地 Unix socket 转发。

---

## 二、需要解决的问题清单

### P0：影响可用性/安全性的核心问题

| 编号 | 问题 | 现状 | 目标 |
| --- | --- | --- | --- |
| S-01 | 只支持一台远端 | 单 `host`/单 `ssh` 服务实例、会话级 backend 切换 | 多远端注册；每次 SSH 工具调用用参数选择 host，可并发/隔离 |
| S-02 | 依赖系统 OpenSSH | `Command::new("ssh")`，缺少 ssh 即失败 | 自研/内置 SSH 客户端，不依赖系统 ssh |
| S-03 | 不支持密码认证 | `BatchMode=yes` 禁止交互密码 | 从加密 vault 取密码进行非交互密码认证 |
| S-04 | 不管理 SSH 证书/密钥 | 只能依赖外部 OpenSSH 配置 | 支持证书、私钥/agent、证书 CA 校验与配置 |
| S-05 | 没有加密凭据 vault | `.credentials.yaml` 明文 YAML | 密码等敏感值进入加密 vault，不落明文 |
| S-06 | helper 不能自动部署 | 人工上传 + 人工算 hash | 探测远端架构并按需上传/校验/启动 helper |
| S-07 | 本地/远端路径不对齐 | 直接把本地 cwd 当远端路径 | 远端路径由 SSH 工具参数显式表达；若保留本地集成则显式映射 |
| S-08 | TUI 无可观察性 | 无主机/状态/远端标识 | header/footer/`/status`/工具卡/日志完整展示 |
| S-09 | 主机密钥信任不可管理 | 固定 `StrictHostKeyChecking=yes` + 外部 known_hosts | 自有 host key 校验、指纹展示、信任导入/拒绝策略 |
| S-10 | 无重连/状态恢复 | 非重连连接，断线即失效 | 明确重连策略、状态机、操作幂等边界与恢复 UX |

### P1：影响日常体验与运维的问题

| 编号 | 问题 | 现状 | 目标 |
| --- | --- | --- | --- |
| S-11 | `/plugins` 看不到内置 SSH 行 | inventory 只看 profile/home patch | 装配视图/远端管理中可见 SSH 行与状态 |
| S-12 | 多入口不一致 | TUI 内置 env 门控，其他入口手工 patch | 统一的多主机配置与入口启用方式 |
| S-13 | 远端 sandbox runner 缺省不可用 | 依赖远端 bwrap/landlock-run | 探测能力、明确诊断、可随 helper 分发 runner |
| S-14 | 远端文件 watch 不支持 | 直接拒绝 | 记录为已知限制，按需补远端 watch 协议 |
| S-15 | 远端认证/连接错误可读性差 | 工具错误文本 + 日志文件 | 结构化错误码、TUI 可见状态、可操作提示 |
| S-16 | 错误可能泄露敏感信息 | 需要专项审计 | 密码/口令/证书私钥/签名不进入日志、事件、argv、环境 |

### P2：增强项

| 编号 | 问题 | 说明 |
| --- | --- | --- |
| S-17 | 无连接池/复用策略 | 多会话同主机是否复用连接、配额与隔离需定义 |
| S-18 | 无远端健康检查/诊断命令 | 建议提供连接自检、握手/权限/沙箱探测 |
| S-19 | 与 dsh SSH 行为差异 | 自研 SSH/多主机/密码认证需按 PRD 19.2 正式登记偏差 |
| S-20 | 测试覆盖缺口 | 无“无 OpenSSH 环境”、多主机、证书/密码/vault、上传 helper 的完整 e2e |

---

## 三、用户明确提出的目标需求

以下为 2026-12-20 用户裁决补充的需求，后续实现必须覆盖。

### R-01 多台远程主机（工具参数级路由）

必须支持配置多台远端，而不是只有一个 `FR_SSH_HOST`/单 `host`：

- **核心语义（用户明确）**：SSH 对 fr 来说只是一个工具；连接哪一台远端、执行什么命令都由**工具参数**决定，不要求会话创建时绑定/锁定某台主机；同一会话可以按调用选择不同主机；
- 主机注册表：每台主机有稳定 id、SSH 连接参数、认证引用、helper 配置、可选 sandbox/路径默认值；
- 工具面：
  - 模型/调用参数携带目标主机（如 `host`，缺省时可回落配置的默认主机）；
  - 命令/工作目录/文件操作等目标语义通过工具参数显式表达；
  - 同一会话内可自由切换主机，不需要“会话级当前主机”作为唯一状态；
- 连接管理：
  - 支持同一 `fr` 进程内同时存在多个远端连接（按主机 id 复用/隔离）；
  - 每台主机独立的连接、认证、helper hash/版本、沙箱能力；
  - 工具执行不得串用另一主机的连接；
- 隔离/并发：多主机并发调用有独立的请求配额、取消和清理语义；
- TUI：见 R-06（SSH 操作自动弹窗展示，不再依赖会话级主机切换 UI）。

### R-02 认证必须支持证书、密码、helper hash

认证/信任必须覆盖：

1. **SSH 证书认证**
   - **支持用户证书**（OpenSSH user certificate 格式，`*-cert-v01@openssh.com`）与 CA 信任配置；
   - 证书主体/principals、有效期、签名 CA 校验；
   - 证书私钥来源：不落明文配置；支持加密私钥/agent/vault 引用；
   - 明确证书吊销/过期/CA 不匹配的 fail-closed 行为；
   - **主机证书**本轮不作为要求（概念见附录九；主机身份仍通过主机公钥 + known_hosts/指纹确认校验）。

2. **密码认证**
   - 支持 SSH password 认证（以及是否支持 keyboard-interactive 需明确，建议至少支持 password，可选 keyboard-interactive）；
   - **密码不能以明文形式出现在配置文件、环境变量、命令行参数、日志、错误、进程列表中**；
   - 密码必须提前保存到**加密 vault**，连接时按凭证引用解析；
   - 支持密码轮换后热更新/重连（按 vault 更新语义）；
   - 认证失败要有明确错误分类（凭据缺失/错误/被拒/需要交互/主机不可达）。

3. **helper hash**
   - 保留并强化 helper 完整性校验：
     - 配置可显式 pin 期望摘要；
     - 自动上传场景由内置清单提供期望摘要，上传后校验；
     - 远端执行前/hello 握手校验实际 helper 摘要；不匹配直接拒绝连接；
     - 错误文案与状态在 TUI 可见；
   - helper hash 是传输后的完整性 pin，**不能替代 SSH 用户认证与主机认证**。

4. **认证方式选择/回退顺序**
   - 每台主机可声明允许的认证方式集合及优先级（如 cert → publickey → password）；
   - 不得在未配置时静默降级到不安全的认证方式；
   - 明确的 fail-closed 规则与可读诊断。

### R-03 使用加密 vault 保存密码（自研，选定 Rust 加密库）

密码必须提前保存到加密 vault，而不是明文 `.credentials.yaml`。用户已授权由实现方自行选择合适的 Rust 加密库开发：

- **选型（本次定稿）**：使用纯 Rust 的 **`age` crate**（age 文件加密，口令模式使用 scrypt；不依赖 OpenSSL/系统动态库）实现加密 vault，并配合 `zeroize` 做内存清理；实现前验证其依赖树满足项目静态链接红线与 Windows/musl 目标。
  - vault 文件建议路径 `<FR_HOME>/vault.age`（或独立 `fr-vault` 模块管理的文件）；
  - 内容为加密后的凭证映射（凭证引用 → 密文值/证书引用等），整库用 age 口令加密；
  - 解锁口令通过 TUI 隐藏输入/CLI 提示获取（不进入 argv/env/history）；后续可选接入 OS keyring 保存/包装解锁密钥，但不依赖它；
  - 文件权限 0600/目录 0700；锁文件 + 原子写；损坏/解密失败 fail-closed；
  - 解锁态仅在进程内存，使用后零化（zeroize），不进入 logs/panic/argv/env；
  - headless/无人值守场景需提供明确的解锁路径（如显式解锁文件/受控 stdin），不得回退到明文存储；
- 配置中只出现凭证引用（如 `password-ref: ssh/build-01/password`），不出现密码值；
- vault 变更事件应能让 SSH 连接按新值认证/重连（或至少下次连接使用新值）；
- TUI/CLI 管理入口需支持设置/更新/删除密文（输入不显示、不回显、不进历史）。

### R-04 不使用系统 OpenSSH，使用纯 Rust SSH 库实现客户端

由于部分系统可能没有 OpenSSH（用户同时明确要求**支持 Windows 客户端**），SSH 传输必须由 fr 自己实现：

- **完全移除系统 OpenSSH 路径**：不调用 `ssh`/`scp`/`sftp` 可执行文件，不保留 `Command::new("ssh")`、`ssh -O forward/cancel` 兼容分支；
- **使用纯 Rust SSH 库**（用户已确认）：具体 KEX/主机密钥/加密算法以所选库支持能力为准，选中库后需列出实际支持矩阵和降级策略；
  - 仍需覆盖常见 OpenSSH 服务器的基本互操作（理论算法族包括 curve25519/ed25519/rsa-sha2/aes-gcm/chacha20 等，最终以库能力为准）；
  - 注意算法降级/弱算法拒绝与可配置策略；
- 认证：
  - `publickey`（普通公钥）；
  - SSH 证书（`*-cert-v01@openssh.com`）及 CA 验证；
  - `password`（来自加密 vault，不进 argv/日志）；
  - 是否支持 `keyboard-interactive` 随所选库/需求确定；
- 连接与通道：
  - session 通道 `exec`（用于启动 helper 与流式 stdin/stdout）；
  - **helper 流改为 SSH channel 多路复用**（用户已确认「后者」）：不再使用本地 Unix socket + `-L` streamlocal 转发；
  - 需要支持 SSH 通道流控、窗口调整、关闭/半关闭、取消/断开清理；协议设计需同步评估 `streamAddress`/`streamRelease` 兼容面并登记 PRD 19.2 偏差；
  - **SSH agent 转发与 ProxyJump 目前明确不需要支持**（用户回复）；SSH 端口/TCP 转发也不在本需求范围；
- 连接管理：
  - 心跳/keepalive、超时、取消、优雅关闭、断连错误；
  - **支持自动重连**（用户回复「需要」），与 R-08 一起设计；
- 主机密钥信任（用户已确认）：
  - **兼容读取 OpenSSH `known_hosts`**（至少支持常见明文 host key 行；hashed hostnames 如支持范围允许）；
  - **首次连接必须确认指纹**：未知主机展示 SHA256 指纹，经 TUI/CLI 显式确认后才信任；不得静默 TOFU；
  - 确认后的信任记录持久化（fr 自有信任库或兼容 known_hosts 格式，具体路径/格式实现定稿）；
  - 已知主机密钥变更必须拒绝并提示；
- 跨平台与依赖：
  - **Windows 客户端必须支持**（连接注册表、socket/流传输、文件权限语义都要跨平台；不能依赖 Unix domain socket 转发）；
  - 遵守仓库静态链接红线：禁止 `openssl-sys`/`native-tls` 等链接系统库；纯 Rust crypto 或可静态 vendored 方案；
  - 不得要求目标机安装 OpenSSH 客户端。

> 与现有 dsh 协议关系：helper 的 JSON-RPC 协议与流能力认证可以保留，但流传输由本地 Unix socket forwarding 改为 SSH channel 多路复用；需要同步评估 `streamAddress`/`streamRelease` 协议兼容面并登记 PRD 19.2 偏差。

### R-05 远端没有 helper 时自动上传运行时（含 sandbox runner）

远端可能没有预装 `fr-ssh-helper`，必须支持按需分发；用户明确回答「需要」，且 sandbox runner 也属于需要随需分发的运行时：

- **探测**：
  - 通过已建立的 SSH 会话探测远端平台（OS、架构、libc/ABI 兼容性、可写目录、是否有已有 helper / runner）；
  - 检查已有 helper：路径存在、可执行、版本/协议、SHA-256 是否符合当前期望；
  - 探测失败时给出明确分类，不静默继续。
- **上传**：
  - 客户端内置或随发行包携带受支持目标的 helper 与 sandbox runner 制品清单（target triple / 架构 / 摘要 / 大小）；
  - 远端缺失或不匹配时上传匹配制品；
  - 上传通道不依赖系统 `scp`/`sftp` 可执行文件（复用自研 SSH channel/exec 传输；可分块流式传输）；
  - 目标路径策略：
    - 用户配置 `helper` 优先；
    - 未配置时使用远端用户可写缓存路径（如 `$HOME/.cache/fr/ssh/helper/<version>/<hash>/fr-ssh-helper`）；
    - 避免默认依赖 `/tmp` 可执行（考虑 `noexec` 挂载）；路径不可用时回退并报明确错误；
  - 完整性/原子性：
    - 写入临时文件 → 校验长度/SHA-256 → `chmod 0700`（或至少可执行权限）→ 原子 rename；
    - 校验失败删除临时文件并拒绝启动；
    - 支持已有同 hash 文件复用，避免重复上传；
    - 清理旧版本/并发上传竞争策略明确；
  - 启动：
    - 上传后按既有 hello 握手校验 `hash`/`kind`/`protocol`/`workspace`；
    - 不匹配时 fail-closed 并显示原因；
    - 上传需要远端 shell/基础工具（`sh`、写文件、rename/chmod）；需记录最低远端 POSIX 环境要求；
  - **sandbox runner**：随 helper 一并探测/上传（如 `fr-landlock-run`；bwrap/系统 runner 可探测已有能力）；若默认 workspace-write 需要它，应纳入 bootstrap 清单或给出清晰诊断；
  - **安全**：自动上传必须验证制品来源/摘要；不得通过不安全的明文通道上传密码等敏感信息（密码只用于 SSH auth，不经 helper 上传）。

### R-06 TUI 中远程 SSH 相关操作显示（使用 SSH 时自动弹窗）

用户明确要求：**在使用 SSH 时自动弹出窗口，显示远程的 SSH 操作**。

- **自动弹窗**
  - 当会话中发生 SSH 调用时，TUI 自动打开远端操作窗口/面板（不要求用户先手动命令）；
  - 窗口至少展示：
    - 目标主机（host id / 地址）；
    - 正在执行的命令/操作类型；
    - 状态（连接中/认证中/运行中/成功/失败/重连中）；
    - 实时输出/错误摘要（长输出可滚动/截断规则需定义）；
    - 认证方式/helper 状态等必要上下文（不显示任何密钥/密码）；
  - 支持多个并发/连续 SSH 操作时区分主机与操作条目；窗口可关闭/重新打开，不阻塞会话主输入；
  - 无 SSH 操作时不自动打扰用户。
- **状态与诊断**
  - `/status` 可补充当前 SSH 连接/最近操作摘要（host、状态、认证方式、helper 版本/摘要前缀、最近错误）；
  - 连接失败/断线/重连/helper 校验失败在 TUI 内以 notice/窗口状态显示，不仅写 diagnostics 日志；
  - `/key`/vault 管理入口支持 SSH 密码/凭据引用的设置（密文输入、不回显、不进历史）。
- **工具与日志**
  - SSH 工具卡带主机标识；错误信息包含主机上下文与结构化原因；
  - 会话事件/日志记录远端主机标识与操作摘要，便于回溯；若涉及会话格式变更需按协议治理评估。

### R-07 本地/远端路径语义（按「SSH 作为工具」修正）

- 在「SSH 是工具、host/命令/路径由工具参数给出」的语义下，远端路径应显式作为工具参数表达，不再依赖把本地会话 cwd 隐式当远端路径；
- 若仍保留文件工具/会话 cwd 的远端集成，则必须提供显式的主机级本地根 ↔ 远端路径映射，不允许两边路径不一致时静默误用；
- 远端返回路径在 TUI/工具结果中明确标注远端身份/路径；
- 跨主机切换时不得沿用上一台主机的路径语义；多主机/无根目录/绝对路径越界策略需明确；
- 工作 directory / 策略 `workspace_root` 的远端语义需与远端沙箱策略一致。

### R-08 可靠性与错误处理

- 连接状态机：disconnected / connecting / authenticating / ready / degraded / reconnecting / failed；
- **需要自动重连**（用户回复「需要」）：明确重连策略、退避上限、仅对幂等读操作自动重试；
- 变更类操作在断连时保持「结果未知」语义，绝不自动重放；
- 重连后 helper 会话/租约/远端进程清理行为明确；
- 连接失败、认证失败、helper 校验失败、路径映射失败、沙箱不可用均有结构化错误码与可操作提示；
- 多主机并发下的连接/请求配额、取消、清理与资源释放可测试。

---

## 四、设计约束与安全红线

1. **不出明文密码**：密码只在 vault 解密后进入内存，经 SSH password auth 发送；不得写入配置、日志、事件、错误、panic、argv、环境变量、诊断导出。
2. **不依赖系统 ssh**：不调用 `ssh`/`scp`/`sftp` 可执行文件，不依赖 OpenSSH 配置解析器；**不保留系统 OpenSSH 使用路径**（用户明确）。主机密钥信任兼容读取 OpenSSH `known_hosts`，首次连接需确认指纹（用户明确）。
3. **跨平台**：客户端必须同时支持 Windows 与 POSIX；不得依赖 Unix domain socket 转发。
4. **静态链接红线**（AGENTS.md）：禁止 `openssl-sys`/`native-tls`、`pkg-config` 系统库和 `#[link(...)]` 系统动态库；纯 Rust SSH 库及其密码学依赖必须满足该约束，并验证 musl/glibc 目标。
5. **fail-closed**：
   - 主机密钥/证书校验失败拒绝连接；
   - helper 摘要不匹配拒绝执行；
   - vault 无法解锁/凭据缺失拒绝认证，不降级匿名/明文；
   - 远端沙箱不可用时报 `sandbox-unavailable`，不静默本地回退；
   - 路径映射缺失/越界拒绝或明确报错。
6. **凭据/密钥生命周期**：
   - 支持凭据引用而非字面量；
   - 支持更新/删除/轮换；
   - 解锁内存可零化、文件权限严格、锁/原子写/损坏保护；
   - 明确是否允许导出/备份 vault 以及加密格式版本。
7. **协议与兼容**：
   - helper RPC 协议版本管理，支持版本协商/升级；
   - helper 流改为 SSH channel 多路复用，评估 `streamAddress`/`streamRelease` 协议兼容和 PRD 19.2 偏差；
   - 自研 SSH 与现有 fr helper 兼容；与 dsh Node helper 的互操作不在本要求内但需在 PRD 偏差中明确；
   - **不保留**旧单主机 `FR_SSH_*` env 与 `launch.kind: node-script` 兼容面（用户明确「不保留」）。
8. **可测试性**：
   - 测试环境必须覆盖“系统没有 OpenSSH”的镜像/容器，以及 Windows 客户端；
   - 主机密钥/证书/密码/vault/上传/多主机/工具参数路由/自动弹窗都要有自动化或 tmux/快照测试。

---

## 五、建议配置/接口草案（按「SSH 是工具」调整，非最终）

> 以下仅记录方向，具体 schema 需按命名规范、权限和 PRD 合约流定稿。
> 关键：主机选择是**工具参数**，不是会话全局开关；host 注册表只提供连接/认证/helper 配置。

主机注册表示意：

```yaml
- id: ssh-hosts             # 多主机注册与服务（示意）
  name: fr-ssh
  config:
    default-host: build-01
    hosts:
      build-01:
        address: 10.0.0.12
        port: 22
        user: dev
        host-key:
          # 兼容读取 OpenSSH known_hosts；首次未知主机展示指纹并确认
          known-hosts: ~/.ssh/known_hosts
          # 可选：预先 pin 的指纹 "SHA256:..."
        auth:
          methods: [certificate, publickey, password]
          certificate-ref: ssh/build-01/cert
          private-key-ref: ssh/build-01/key
          password-ref: ssh/build-01/password   # 必须指向加密 vault
        helper:
          mode: auto        # 自动探测/按需上传（含 sandbox runner）
          path: /home/dev/.cache/fr/ssh/helper/fr-ssh-helper
          hash: <sha256>    # 可选 pin；自动上传由内置清单校验
        sandbox:
          runner: auto      # auto | bwrap | landlock | none
```

工具参数示意（概念，不是最终工具名/schema）：

```json
{
  "host": "build-01",
  "command": "git status --short",
  "cwd": "/home/dev/project"
}
```

需要明确规定：

- 工具名/动作集（单一 `ssh` 工具还是多个工具）、参数 schema、默认 host 行为；
- `hosts` 的键/值形状、端口/用户/地址格式；
- 认证方式回退是否严格按声明顺序、是否允许 password 回退；
- `host-key`：兼容读取 `known_hosts`；首次未知主机必须展示指纹并确认，确认后持久化；
- helper/runner 自动上传路径、并发与清理策略；
- vault 引用语法与现有 `credentials` 服务的兼容/扩展关系；
- 旧 `FR_SSH_*`/`node-script` 配置不保留，迁移文档需明确告知。

---

## 六、验收与测试矩阵（实现时必须覆盖）

### 功能矩阵

| 维度 | 用例 |
| --- | --- |
| 无 OpenSSH | 容器内移除 `ssh`/`scp`/`sftp` 可执行文件，仍能连接并执行 SSH 工具操作；Windows 客户端同样可用 |
| 多主机 | 同一会话按工具参数切换/并发访问多台主机；互不串连接；各主机连接/认证/helper 独立 |
| 认证 | 公钥、用户 SSH 证书（有效/过期/错误 CA/错误 principal）、密码（正确/错误/vault 缺失/vault 锁定） |
| helper hash | pin 匹配/不匹配、远端已有 helper、篡改/替换后拒绝、自动上传后校验 |
| 自动上传 | 远端无 helper/runner、不同架构/平台、可写/不可写 home、`/tmp` noexec、上传中断/校验失败回滚、已有同 hash 复用 |
| 主机密钥 | 兼容读取 OpenSSH known_hosts；首次连接展示指纹并等待确认；已知主机变更拒绝并提示 |
| 路径语义 | host/命令/路径均作为工具参数；远端路径明确标注；如保留本地集成则映射正确/越界拒绝 |
| TUI 显示 | 使用 SSH 时自动弹出远端操作窗口（host/命令/状态/输出）；断连 notice；`/status` 摘要；vault 输入不回显 |
| 沙箱 | 远端 bwrap/landlock 可用、不可用 fail-closed、自动上传 runner、danger-full-access 调试路径 |
| 可靠性 | 心跳、超时、取消、自动重连状态机、断连结果未知不重放、多主机并发配额、清理远端进程 |
| 安全 | 密码/私钥/口令不在日志/事件/argv/env/panic 中；vault 权限、锁定、零化；证书校验 fail-closed |

### 回归/门禁要求

- 现有 `fr-ssh` 相关单测与 `ssh_direct`/e2e 全部继续通过（或按新协议有明确迁移测试）；
- 新增“无 OpenSSH 环境”集成测试；
- 新增多主机/证书/密码/vault/自动上传/TUI 展示测试；
- 按仓库要求执行 `cargo fmt`、`cargo clippy -D warnings`、目标测试、`scripts/check.sh` 全量门；
- 若涉及 PRD/需求/合约变更：同步 `doc/prd.md` 19.2 偏差条目、requirements/intake/specs 与生成目录文档。

---

## 七、用户已确认的决策（2026-12-20 最终回复）

1. **客户端平台范围**：**同时支持 Windows**（不能只做 POSIX client）。
2. **SSH 实现依赖**：**使用纯 Rust SSH 库**；KEX/主机密钥/加密算法以所选库支持能力为准（选定库后列出支持矩阵）。
3. **多主机选择语义**：**允许会话内切换；SSH 对 fr 来说仅是一个工具，连接哪台远程、执行什么命令都是工具参数**。不采用会话级绑定单台主机的模型。
4. **认证**：支持证书、密码、helper hash；密码预先保存到加密 vault。
5. **helper 自动上传**：**需要**自动探测/上传 `fr-ssh-helper`；sandbox runner 也按需一并上传/探测。
6. **helper 流传输**：**改为 SSH channel 多路复用**（不采用本地 Unix socket + streamlocal 转发）。
7. **重连**：**需要自动重连**；需设计幂等重试与「结果未知」边界。
8. **TUI 展示**：**在使用 SSH 时自动弹出窗口，显示远程的 SSH 操作**。
9. **兼容/迁移**：**不保留**现有 `FR_SSH_*` 单主机 env 与 `launch.kind: node-script` 兼容面。
10. **旧实现处置**：**不需要保留对系统 OpenSSH 的使用**（彻底替换为纯 Rust SSH 客户端）。
11. **SSH agent 转发 / ProxyJump**：**目前都不需要支持**。
12. **主机密钥信任**：**兼容读取 OpenSSH `known_hosts`；首次连接要确认指纹**；确认后持久化，主机密钥变化拒绝。
13. **加密 vault**：由实现方选定合适的 Rust 加密库自研——本文选定 **`age` crate（纯 Rust）+ `zeroize`** 实现 `<FR_HOME>/vault.age`，口令解锁，后续可选 OS keyring 包装解锁密钥。
14. **SSH 证书范围**：**支持用户证书**；本轮不要求主机证书（概念见附录九）。

## 八、实现阶段需定稿的技术细节（无需用户再裁决）

以下由实现方按设计/合约流决定，不阻塞需求理解：

1. 具体纯 Rust SSH 库及算法支持矩阵（KEX、主机密钥、加密/MAC、证书算法）；
2. `known_hosts` 兼容解析范围（明文/哈希主机名）与确认后信任记录的持久化格式/路径；
3. vault 的解锁交互细节（TUI 隐藏输入、headless 受控解锁）与可选的 OS keyring 集成；
4. 用户证书 CA/principals 配置位置、吊销/过期错误文案；
5. helper/runner 自动上传目录、版本清理、并发竞争与失败回滚细节；
6. SSH channel 多路复用的具体帧/流映射与 `streamAddress`/`streamRelease` 迁移方案；
7. SSH 工具名、参数 schema、默认主机与确权/审批策略。

## 九、附录：术语解释

- **SSH agent 转发（ForwardAgent）**：把本机 `ssh-agent` 的认证能力通过已建立的 SSH 连接转发到远端，让远端进程可以拿它继续 SSH 到其他机器。它不用于本需求的日常远端执行，且会增加远端可冒用本机密钥的风险；本轮不支持。
- **ProxyJump（跳板机）**：客户端先连接一台跳板/堡垒主机，再通过它建立到目标主机的 SSH 隧道（OpenSSH 的 `-J` / `ProxyJump`）。常用于目标机不可直连的场景；本轮不支持。
- **SSH 用户证书 vs 主机证书**：
  - **用户证书**：由 CA 签发的用户公钥证书（`*-cert-v01@openssh.com`），服务器据此验证“这个用户及对应公钥被 CA 授权”；fr 本轮支持用户证书认证。
  - **主机证书**：由 CA 签发给“服务器主机公钥”的证书（服务器在密钥交换时出示 `ssh_host_*_key-cert.pub`），客户端可用 CA 公钥验证服务器身份，从而不必逐台维护 known_hosts。本轮不要求主机证书；服务器身份仍按主机公钥 + known_hosts/首次指纹确认来校验。

## 十、远程连接与认证步骤（流程定稿）

一次 SSH 工具调用连接目标主机的认证顺序必须严格如下（主机身份未确认前不得发送用户凭据）：

1. **解析目标与准备凭据**
   - 工具参数给 `host`（主机 id），查主机注册表得到地址/端口/用户/认证配置；
   - 如果需要密码或加密私钥，先解锁加密 vault 并按引用取出对应凭据（仅内存，不落日志/argv/env）。
2. **建立 SSH 传输与密钥交换**
   - 纯 Rust SSH 客户端连接目标地址并执行 SSH-2 版本交换、KEXINIT、密钥交换；
   - 服务器在 KEX 中出示主机公钥。
3. **主机身份认证（先于用户认证）**
   - 读取并校验配置的 OpenSSH `known_hosts`（以及 fr 信任库）；
   - 已知主机且公钥匹配 → 继续；
   - 已知主机但公钥不匹配 → 立即拒绝并显示新旧指纹，不发送凭据；
   - 未知主机 → 展示主机公钥类型 + SHA256 指纹，TUI/CLI 等待用户显式确认；确认后写入信任记录并继续，拒绝则中止。
4. **用户认证**
   - 按主机声明的允许方式与顺序尝试（如 `certificate` → `password`）；不得在未允许时静默降级；
   - **用户证书**：使用证书对应私钥完成 `publickey` 签名认证，由服务器校验 CA 签名、principals、有效期；
   - **密码**：从解密后的 vault 取密码，走 SSH `password` 认证；使用后零化内存，绝不打印/记录；
   - 认证成功后进入已加密的 SSH 会话；所有方式失败则返回结构化认证失败，不启动 helper。
5. **Helper 引导与完整性校验（SSH 会话已建立之后）**
   - 探测远端平台与已有 helper/sandbox runner；
   - 缺失或摘要不匹配时按内置制品清单通过 SSH channel 自动上传 helper（及所需 sandbox runner），原子写入、设置可执行权限并校验 SHA-256；
   - 启动 helper 并执行 hello 握手，校验协议版本、`helper-hash`、launch kind、workspace；不匹配立即拒绝并清理；
6. **流与会话授权**
   - helper 流通过 SSH channel 多路复用建立；每条流继续执行 capability 派生认证握手；
   - 通过后该 SSH 工具调用才可执行远端文件/命令/终端/沙箱操作。

> `helper hash` 是第 5 步的 helper 完整性校验，不是第 4 步的 SSH 用户登录认证；它不能替代主机认证或用户认证，但任何一步失败都必须 fail-closed。

### 10.1 安全前提：密码不进对话/日志

- 用户不应把明文密码直接发在对话里：fr 的会话日志会记录用户消息；
- 正确做法是用户通过 TUI/CLI 隐藏输入把密码写入加密 vault，配置只保存 `password-ref`；
- 工具调用参数、模型上下文、日志、事件、argv、环境变量中都不出现密码；
- 如果密码已在对话中出现过，按已暴露处理并建议轮换。

### 10.2 场景 A：用户给出 IP、账户、密码

例如用户提供 IP `10.0.0.12`、账户 `dev`、密码 `***`：

1. **登记主机**
   - 在主机注册表创建/更新记录（未给主机名时可用 IP 或请用户命名 host id）：
     - `address: 10.0.0.12`、`port: 22`（缺省）、`user: dev`；
     - `auth: password`；
     - 配置只写凭据引用 `password-ref: ssh/<host>/password`，不写密码。
2. **写入加密 vault**
   - 不把对话中的密码抄进配置文件/工具参数/日志；
   - 提示用户通过安全隐藏输入重新录入（或引用 vault 中已有条目），由 `age` vault 加密落盘；解锁后仅内存使用。
3. **建立连接并完成主机认证**
   - 纯 Rust SSH 客户端连接目标地址并完成 KEX；
   - 读取 `known_hosts`/fr 信任库：
     - 已有且公钥匹配 → 继续；
     - 无记录 → 展示公钥类型 + SHA256 指纹，等待用户确认后写入信任记录；拒绝则中止；
     - 已有但公钥不匹配 → 立即拒绝并提示主机密钥变更；
   - 主机确认前不发送密码。
4. **用户认证**
   - 按 `password-ref` 从 vault 解密密码到内存，走 SSH `password` 认证；
   - 成功后零化内存；失败返回结构化错误，不启动 helper、不执行命令。
5. **Helper 引导与执行**
   - 探测远端平台与已有 helper/runner；缺失或不匹配则通过 SSH channel 自动上传并校验 SHA-256；
   - 启动 helper，hello 握手校验协议版本、`helper-hash`、launch kind、workspace；
   - 通过后建立 channel 流，执行命令；TUI 自动弹出远端操作窗口显示主机、命令、状态、输出。

### 10.3 场景 B：用户只给出服务器名，没有 IP

例如只说“连一下 `prod-build-01`”：

1. **查已配置主机/别名**
   - 先查 fr 主机注册表是否有 `prod-build-01`；
   - 有记录则直接使用其地址、端口、用户、认证引用；
   - 不凭猜测补全。
2. **名称解析**
   - 把 `prod-build-01` 作为 DNS 主机名解析（A/AAAA）；
   - 解析成功后，用**主机名 `prod-build-01`**作为身份查询 `known_hosts`/信任库（而不是只用解析出的 IP 作为身份）；
   - 解析失败则明确报错，请用户提供 IP 或建立名称→地址映射；
   - 不调用系统 `ssh`，也不依赖 OpenSSH 的配置解析器；若后续增加 `~/.ssh/config` 导入需作为显式迁移功能另行确认。
3. **补齐认证信息**
   - 主机注册表已有用户/认证配置则复用；
   - 没有则向用户询问登录账户与认证方式（用户证书或密码；密码必须经加密 vault 安全输入，不在对话中索取明文密码）；
   - 不假设当前本地用户名。
4. **首次主机确认**
   - 即使 DNS 解析成功，首次连接仍展示主机公钥 SHA256 指纹并等待确认；
   - 确认后按主机名保存信任；若后续同名主机公钥变化，拒绝并提示，不自动信任。
5. **后续步骤**
   - 同 10.2：vault/证书认证 → helper/runner 自动上传与校验 → 执行远端操作 → TUI 自动弹窗显示。

### 10.4 输入/处理速查

| 用户输入 | 处理方式 |
| --- | --- |
| IP + 账户 + 密码 | 登记主机（只存 `password-ref`）→ 密码安全写入加密 vault → known_hosts/首次指纹确认 → SSH 用户认证 → helper 上传/校验 → 执行 |
| 只有服务器名 | 查主机注册表，否则 DNS 解析 → 仍以主机名做 known_hosts/指纹确认 → 缺账户/认证则询问（密码走 vault）→ 后续同上 |
| 名称无法解析 | 明确报错，请用户提供 IP 或配置映射；不猜测、不调用系统 OpenSSH |
| 首次连接 | 必须展示指纹并等待确认；确认前绝不发送用户凭据 |
| 密码 | 不进配置、不进工具参数、不进日志；只存在于加密 vault 与解锁后的内存 |
