spec: task
name: "M5 W6-e web runtime 旗标面 + URL 行 + 静态 dist 面真装配认领"
satisfies: [REQ-FR-WEB-W6E]
tags: [web, entry, runtime, static, m5]
---
## 意图

`fr --profile web` 能装配、能服务 `/api`，但三条用户可见面从未存在：①附录 §9.3 的命令行旗标面（`--host/--port/--tls-cert/--tls-key/--public-url/--trusted-host/--no-open/--help`）零解析——真机 `--port 7788` 被静默丢弃仍绑 3080、`--help` 挂起到 exit 124；②URL 行/暴露警告/浏览器交接/SSH 抑制/`FR_WEB_URL` 全缺——启动后 stderr 一片空白；③`FR_WEB_DIST` 设置后 `GET /` 恒 404——`claim_fallback` 的唯一调用方是单元测试。三者叠加使附录 §13 第 1 条（浏览器带 token 走通完整 turn）在真机结构性不可达：无 index 即无 token 交换，无 cookie 即无 `/api`。

本片按 dsh 三个真源逐源落地（`bundle/web-app/src/startup.ts`、`public-url.ts`、`index.ts` 的 `apply()`、`host/frontend-static/src/index.ts`），并根修一条装配方向缺陷。

## 决策

- **旗标值经 activation 期解析后覆盖行配置**（PRD 19.2 条 77，2026-11-28 用户裁决）：dsh 把旗标做成 `webStartup` 服务，各行用 `!!js ctx.webStartup.host ?? '127.0.0.1'` 惰性读。fr 的 `!!js` 子集在编译期求值、只支持 env 字面量/`??` 链/相等比较/平台三元/profile-context 布尔，**不能读服务**（`crates/fr-config/src/cond.rs`）。故旗标在 `fr-web` 的 `web_startup` 模块解析，并在 listener 绑定前 `apply_overlay` 覆盖到声明行配置（旗标胜配置 = dsh 的 `??` 优先序）。可观察面与 dsh 逐字一致，差异只在值的传输路径。
- **三种跨行通信一律「提供方 emit + 消费方 listen」，禁止入口在自己帧里 require**（PRD 19.2 条 78）：URL 行由 connection 行在 attach 完成后经 `web/runtime/ready {authenticatedUrl, advertisedRoot}` 交出，`fr-web` 的 descriptor 声明 `listen` 该事件。实测反例：在 entry 自身 `adopt` call 帧内 `require connection#limits` 会与 connection 的 attach 帧闭成 `reentrancy_cycle`（`44 -> 21 -> 44`），并使 `web_assembly_registers_session_descriptors` 立刻红（git stash 基线对比确认）。因此 `fr-web` 保持**零静态 inject**（W0 不变量原样保住）。
- **attach 的 surface 必须有 origin 兜底**：`attach_payload` 原用 `setup_config` 原始 `public-url`（未设即 null），连接行无根可认证 → URL 行恒裸 origin。改为「overlaid document + `public_url ?? listener.origin()`」（dsh `publicUrl ?? getOrigin()`）。
- **`FR_WEB_DIST` 语义是目录**：`web/dist`，index 是 `<dist>/index.html`。原 `DistConfig::from_index(FR_WEB_DIST)` 把目录当 index 文件用，`serve_static` 恒 404；新增 `from_directory`。
- **dist 解析三档 + 不可服务即告警（2026-11-30 用户实测 web 启动 `/` 404 根修，条 78 的补充面）**：显式 `--dist <dir>` 旗标（`web_startup` 解析、`apply_overlay` 落到行 `dist` 键）、否则 `FR_WEB_DIST` 环境变量、二者皆无时仅当启动目录下 `web/dist` 含 `index.html` 才采用默认目录。`resolve_dist` 给出 (DistConfig, 来源)；`dist_warning` 在「无 dist」或「dist 缺 index」时打印一行点名来源与修复的 stderr 警告——`fr --profile web` 从仓库根裸启动即可服务 `/`（默认发现 web/dist），非检出目录则响亮告警而非静默 404。此前 dist 只走 `FR_WEB_DIST` 环境变量且不可服务时完全静默，用户 `./target/release/fr --profile web` 得 404 而无任何提示。
- **boot-ready tail 无条件**：`render_index` 原来只在有 contributors/taps/fallback rows 时调 `render_index_injections`，无注入行时 tail 完全缺失。改为「无任何注入源时仍渲染一次空 rows」，因为客户端 entry 要 await 该 promise。
- **暴露警告只按 listener 协议判**：明文 HTTP 且非 loopback 才警告；HTTPS 监听不警告，广告根不豁免（dsh `apply()` 的 `ctx.webServer.protocol === 'http:' && !isLoopbackHost(...)`）。
- **SSH 抑制只压浏览器交接**：`SSH_CONNECTION`/`SSH_TTY` 非空即抑制 open-browser；URL 行与警告照常（dsh `launchedThroughSsh`）。
- **`--help` 是独立结果而非错误**：打印旗标面并 emit `web/exit {code:0}`，不绑端口（dsh 的 commander action 在 help 路径不 provide `webStartup`，故无 server 绑定）。`web/exit` 是第五入口的退出通道（`headless/exit` 判例）。
- **运行时副作用走注入边界**：`RuntimeHost` trait（print/warn/open_browser/has_desktop/launched_through_ssh/register_web_url）使 11 条决策钉测零副作用（不真开浏览器、不写进程环境）。
- **`FR_WEB_URL` 的模型 shell 注册（PRD 19.2 条 78/143，2026-12-19）**：`fr-tools-builtin` builtin-tools 服务增 `METHOD_REGISTER_ENV_CONTRIBUTOR=206`（载荷 `{name, variables:{key:{description}}, values:{key}}`，固定值 contributor 注册与 dsh 拒绝族）；`fr-web` attach payload 增 `surfaceContext`；`fr-web-connection` 静态 inject 增 `builtin-tools`，在 surfaceContext 为真且广告根非空时以 `web-runtime`/`FR_WEB_URL` 注册广告根（描述 `Advertised URL of the Fly Rafter Web GUI serving this session.`，值不含 token），拒绝使 attach fail-closed；fr-web 仍零静态 inject。
- **启动诊断两处提示是 fr 新增于 dsh 之外**（PRD 19.2 条 85，2026-12-06 用户裁决「(a)+(b) 都做」）：bind 失败（`AddrInUse`）在原始文案后追加「可能已有 fr web 在服务该地址」+ `pkill -f 'fr (--profile )?web'` / 换 `--port` 处置（`bind_failure`）；SSH + print-url + loopback 绑定 + 未设 `public-url` 时 URL 行之后打印转发/换绑提示（`reachability_hint` 随 `plan` 产出、`announce` 打印），转发主机名用 `bind_url_host` 的 URL 形（IPv6 = `[::1]`、loopback `%zone` 丢弃）以免示例命令不可粘贴或注入 shell。两处不改变既有 URL 行、暴露警告、SSH 抑制、退出码。dsh 无此两处提示。

## 边界

### Allowed Changes
- crates/fr-web/src/web_startup.rs
- crates/fr-web/src/runtime_glue.rs
- crates/fr-web/src/plugin_shell.rs
- crates/fr-web/src/static_files.rs
- crates/fr-web/src/index_inject.rs
- crates/fr-web/src/http/listener.rs
- crates/fr-web/src/lib.rs
- crates/fr-web-connection/src/plugin_shell.rs
- crates/fr-wire/src/services.rs
- crates/fr-tools-builtin/**
- crates/fr/src/exit_watcher.rs
- crates/fr/tests/web_entry.rs
- doc/prd.md
- doc/requirements-intake.md
- knowledge/requirements/**
- specs/generated/task-req-fr-web-w0-assembly.spec.md
- specs/generated/task-req-fr-web-w6e-runtime-static.spec.md

### Forbidden
- 不得让 `fr-web` 的 descriptor 声明非空静态 inject（W0 不变量；实测会引入 reentrancy 并让 `web_assembly_registers_session_descriptors` 变红）
- 不得在 entry 的 `adopt`/`call` 帧内 require 任何正在 attach 的行
- 不得把 `FR_WEB_DIST` 当 index 文件路径解析
- 不得伪造 `FR_WEB_URL` 的模型 shell 可见性（registry 注册拒绝或 surfaceContext=false 时必须 fail-closed，不得静默放行）
- 不得让暴露警告被广告根豁免
- 不得让 `--help` 绑端口或返回非 0 退出码
- 不得修改本合约 `satisfies` 的 knowledge 条款

## 完成条件

### Rule: flags — 旗标解析

场景: 全部旗标解析到各自的值
  测试:
    Package: fr-web
    Filter: every_flag_family_parses_to_its_value
  层级: unit
  假设 argv 含 `--host 10.0.0.7 --port 8080 --no-open --public-url https://app.example/ui --trusted-host app.example --tls-cert chain.pem --tls-key key.pem`
  当 解析
  那么 host=10.0.0.7、port=8080、open_browser=false、public_url 归一为 `https://app.example/ui/`、trusted_hosts=[app.example]、tls 两文件命中

场景: 通配 host 以逐字文案拒绝
  测试:
    Package: fr-web
    Filter: a_wildcard_host_is_refused_with_the_dsh_text
  假设 `--host` 取 `0.0.0.0` / `::` / `::0.0.0.0`
  当 解析
  那么 每例拒绝且文案含 `unspecified (wildcard) address` 与 `binding every interface would expose remote code execution`；而 `127.0.0.1`/`::1`/`localhost` 不判通配

场景: 非数字端口拒绝
  测试:
    Package: fr-web
    Filter: a_non_numeric_port_is_refused
  假设 `--port` 取 `eighty` / `-1` / `70000`
  当 解析
  那么 每例拒绝且文案含 `--port must be a number`

场景: 单给 TLS 一件拒绝
  测试:
    Package: fr-web
    Filter: a_partial_tls_pair_is_refused
  假设 只给 `--tls-cert` 或只给 `--tls-key`
  当 解析
  那么 拒绝且文案为 `--tls-cert and --tls-key must be supplied together`

场景: 变参 trusted-host 等价于重复形
  测试:
    Package: fr-web
    Filter: a_variadic_trusted_host_consumes_following_tokens
  假设 `--trusted-host a.example b.example` 与 `--trusted-host a.example --trusted-host b.example`
  当 解析
  那么 两形得同一 trusted_hosts 顺序；后随的 `--port 0` 仍被识别

场景: help 是独立结果且不绑端口
  测试:
    Package: fr-web
    Filter: help_is_an_outcome_and_binds_nothing
  假设 argv 取 `--help` / `-h` / `--port 0 -h`
  当 解析
  那么 三例均判 help（help 出现在任意位置都胜出）

### Rule: public-url — 广告根

场景: 合法根归一尾斜杠
  测试:
    Package: fr-web
    Filter: public_url_accepts_absolute_roots_and_normalizes_the_trailing_slash
  假设 `https://app.example` / `https://app.example/` / `https://app.example/ui` / `http://127.0.0.1:3080`
  当 解析
  那么 依次为带尾斜杠的规范化文本，scheme 为 `https:`/`https:`/`https:`/`http:`

场景: 六类危险形逐条拒绝
  测试:
    Package: fr-web
    Filter: public_url_refuses_every_dsh_hazard
  假设 ASCII 空白、控制字符、非 http(s)、带 query、带 fragment、空 authority、含 userinfo
  当 解析
  那么 每条按 dsh 对应文案拒绝

### Rule: overlay — 覆盖与 help 路径

场景: 旗标覆盖声明值且未命名旗标保留声明值
  测试:
    Package: fr-web
    Filter: the_command_line_overlay_beats_the_declared_row_config
  假设 声明行 `port=3080/open-browser=true` 且 argv 给 `--port 0 --no-open`
  当 应用覆盖
  那么 覆盖后 port=0、open-browser=false；未命名的 host 保持声明值；runtime 键同步

场景: 用法拒绝是致命的
  测试:
    Package: fr-web
    Filter: a_usage_refusal_from_the_overlay_is_fatal
  假设 argv 含 `--host 0.0.0.0`
  当 应用覆盖
  那么 返回含 `unspecified (wildcard) address` 的错误

场景: help 请求 exit 0 且不发 attach
  测试:
    Package: fr-web
    Filter: the_help_path_requests_exit_zero_without_binding
  假设 argv 为 `--help` 且带 host vtable
  当 adopt
  那么 发出 `web/exit` 且 code=0、**未**发 `web/connection/attach`、listener 未绑定

### Rule: runtime — 宣告决策

场景: 暴露警告只按监听协议判
  测试:
    Package: fr-web
    Filter: the_exposure_warning_keys_on_the_listener_protocol_only
  假设 三组（明文非 loopback / HTTPS 非 loopback / 明文 loopback）
  当 判计划
  那么 仅第一组产警告，文案含 `restrict this port to a trusted proxy or network`

场景: SSH 抑制交接但保留 URL 行与警告
  测试:
    Package: fr-web
    Filter: ssh_suppresses_the_browser_handoff_only
  假设 open-browser=true、明文非 loopback、SSH 启动
  当 判计划
  那么 open_browser=false、print_url=true、暴露警告存在

场景: URL 行先于浏览器交接
  测试:
    Package: fr-web
    Filter: announce_prints_the_url_then_opens_the_browser
  假设 print-url 与 open-browser 均真
  当 宣告
  那么 记录序为 URL 行 → opening 提示 → 打开器调用

场景: 打开器失败只警告不失败
  测试:
    Package: fr-web
    Filter: an_opener_failure_prints_the_manual_url_warning_and_does_not_fail
  假设 打开器返回失败原因
  当 宣告
  那么 返回警告含 `could not open the default browser because` 与 `use the fr web URL printed at startup`

场景: no-open 只打印不启动
  测试:
    Package: fr-web
    Filter: no_open_announces_without_spawning
  假设 open-browser=false、print-url=true
  当 宣告
  那么 只打印 URL 行，无打开器调用

场景: 广告根优先 public-url
  测试:
    Package: fr-web
    Filter: the_advertised_root_prefers_the_public_url
  假设 传入 Some("https://app.example/") 与 None
  当 计算广告根
  那么 前者取 public-url，后者取 listener origin

场景: ready 宣告不跨行调用且缺 URL 拒绝
  测试:
    Package: fr-web
    Filter: the_ready_announcement_reads_the_handed_url_without_a_cross_row_call
  假设 收到带 authenticatedUrl/advertisedRoot 的载荷，以及缺 authenticatedUrl 的载荷
  当 宣告
  那么 前者接受；后者拒绝且文案含 `authenticatedUrl`

### Rule: static — 静态 dist 面

场景: dist 目录解析出 index
  测试:
    Package: fr-web
    Filter: the_dist_anchor_resolves_its_index_from_the_directory
  假设 `FR_WEB_DIST=/tmp/web-dist`
  当 构造 DistConfig
  那么 index 为 `/tmp/web-dist/index.html`、root 为 `/tmp/web-dist`

场景: index 无条件带 boot-ready tail
  测试:
    Package: fr-web
    Filter: renders_rows_in_registration_order_with_boot_ready_tail
  层级: integration
  替身: 临时 dist 目录 + 登记 rows 端点
  假设 dist 存在 index.html（该钉测同时覆盖有注入行的渲染序）
  当 请求根路径
  那么 响应含 `__FR_BOOT_READY__` 与 `<base href="./">`

场景: dist 解析按旗标>环境变量>默认 web/dist 顺序
  测试:
    Package: fr-web
    Filter: resolve_dist_prefers_flag_then_env_then_default_index
  假设 同时给出 `--dist` 旗标与 `FR_WEB_DIST` 环境变量，或只给其一，或两者皆无
  当 解析应服务的 dist
  那么 `--dist` 胜过 `FR_WEB_DIST`，二者皆无时仅当启动目录下 `web/dist` 含 index.html 才采用该默认目录（裸检出零配置即可服务、非检出目录保持安静）；旗标与环境变量即使目录缺席也逐字采用

场景: dist 不可服务时打印点名来源与修复的警告
  测试:
    Package: fr-web
    Filter: dist_warning_names_the_missing_origin_and_the_fix
  假设 无任何 dist（无旗标、无环境变量、无默认 index），或解析出的 dist 目录缺 index.html
  当 解析应服务的 dist 后取警告
  那么 无 dist 时警告含「static UI disabled」「--dist」「FR_WEB_DIST」三处修复指引；dist 缺 index 时警告点名来源（`--dist`/`FR_WEB_DIST`）与其路径并指向已构建目录；dist 携带 index 时不告警（`/` 正常服务，绝不静默 404）

### Rule: assembly — 装配方向

场景: descriptor 零静态 inject 且声明 ready 监听
  测试:
    Package: fr-web
    Filter: the_descriptor_declares_the_runtime_ready_listener_and_zero_inject
  假设 读 fr-web descriptor
  当 解析
  那么 `inject` 为空数组、`listen` 含 `web/runtime/ready`

场景: 装配行表与无静态环
  测试:
    Package: fr
    Filter: web_descriptor_graph_has_no_web_cycle
  层级: integration
  假设 web bundle 编译出 loader 文档
  当 检查行集与四工件 descriptor 常量时
  那么 entry==Web、12 行齐、全 Dylib 源、failures 空；fr-web 零静态 inject、connection 恰 credentials 与 builtin-tools 两条边

场景: session 描述符注册不被装配方向打断
  测试:
    Package: fr
    Filter: web_assembly_registers_session_descriptors
  层级: integration
  假设 web profile 真装（临时 FR_HOME、port 0）
  当 经活网关派发 session/list 信封
  那么 到达适配器并答 items 数组，**不**答 reentrancy_cycle

场景: attach 载荷回退到 listener origin
  测试:
    Package: fr-web
    Filter: the_attach_payload_falls_back_to_the_listener_origin
  假设 未设 public-url 的裸行配置
  当 构造 attach 载荷
  那么 scheme=http:、bindHost=127.0.0.1；无绑定 listener 时 surface 为 null（真实入口先绑定，故有值）

### Rule: exit — 退出通道

场景: web/exit 事件名被 host 监听
  测试:
    Package: fr
    Filter: exit_event_names_are_pinned
  假设 读 host exit watcher 的事件名
  当 对比
  那么 `web/exit` 在表内（且 serve_event 把 code 交给通道，由同模块的转发钉测覆盖）

### Rule: browser-e2e — 浏览器门（附录 §13 第 8 条）

场景: 独立门脚本存在且前置 fail-loud
  测试:
    Package: fr
    Filter: web_e2e_gate_carries_its_preconditions
  层级: unit
  假设 读 `scripts/check-web-e2e.sh`
  当 检查前置
  那么 脚本在 `target/debug/fr`、`web/dist/index.html`、Playwright 浏览器任一缺席时非零退出并给出提示；并含 flock 单实例闸

场景: 浏览器门的用例集与 fixme 指向缺陷报告
  测试:
    Package: fr
    Filter: web_e2e_specs_cover_the_acceptance_surface
  层级: unit
  假设 读 `web/tests/e2e/` 与 `web/playwright.config.ts`
  当 检查覆盖面
  那么 存在 boot 冒烟、设置页、附件、roster 四席、TLS、反代用例；依赖真实 turn 的用例带 `test.fixme` 并引用 `doc/w6f-web-turn-not-driven.md`

### Rule: startup-diagnostics — 启动诊断提示（PRD 19.2 条 85）

场景: bind 失败点名残留实例与换端口处置
  测试:
    Package: fr-web
    Filter: an_addr_in_use_failure_names_the_likely_owner_and_the_port_flag
  层级: unit
  假设 listener bind 底层错误为 `AddrInUse`
  当 生成错误文案
  那么 文案以 `webserver: cannot bind <addr>` 开头并含「已在服务该地址」与 `pkill -f 'fr (--profile )?web'` 与 `--port` 处置

场景: 非 AddrInUse 失败保持原始文案
  测试:
    Package: fr-web
    Filter: a_failure_other_than_addr_in_use_keeps_the_raw_text_only
  层级: unit
  假设 listener bind 底层错误不是 `AddrInUse`
  当 生成错误文案
  那么 文案等于原始 `webserver: cannot bind <addr>: <err>`，不含处置句

场景: SSH 下 loopback 绑定打印可达性提示
  测试:
    Package: fr-web
    Filter: the_announcement_prints_the_hint_beside_the_url_line
  层级: unit
  假设 SSH 启动、print-url 打开、绑定地址为 loopback、未设 public-url
  当 计算计划并宣告
  那么 计划带 `reachability_hint`（含 `ssh -L <port>:<host>:<port>` 与 `--host`），提示在 URL 行之后打印

场景: IPv6 loopback 提示用方括号 URL 形
  测试:
    Package: fr-web
    Filter: an_ipv6_loopback_hint_brackets_the_forwarded_host
  层级: unit
  假设 绑定地址为 `::1`（或带 loopback `%zone`）
  当 生成提示
  那么 ssh -L 示例主机为 `[::1]`，原始 `%zone` 文本不出现在提示

场景: 设置了 public-url 时不打印提示
  测试:
    Package: fr-web
    Filter: the_reachability_hint_is_absent_when_a_public_url_advertises_the_root
  层级: unit
  假设 SSH 启动、loopback 绑定、但 public-url 已设
  当 计算计划
  那么 `reachability_hint` 缺省（打印根已是可广告的可达地址）

场景: 非 SSH 或非 loopback 绑定不打印提示
  测试:
    Package: fr-web
    Filter: the_reachability_hint_is_absent_without_ssh_or_on_a_reachable_bind
  层级: unit
  假设 非 SSH 启动但 loopback 绑定，或 SSH 启动但非 loopback 绑定
  当 计算计划
  那么 `reachability_hint` 缺省

### Rule: exposure — 暴露警告（协议值回归钉）

场景: 暴露谓词与真实 listener 协议值一致
  测试:
    Package: fr-web
    Filter: the_exposure_predicate_matches_the_live_listener_protocol_value
  层级: integration
  假设 绑定一个明文 listener
  当 读 `Listener::protocol()` 并喂入暴露谓词
  那么 协议值为 `http:`；非 loopback 判为暴露、loopback 判为安静（防 `://` 形让警告在生产静默失效）

### Rule: shell-env-url — FR_WEB_URL 注册（REQ-FR-WEB-W6E-13）

场景: attach payload 携带 surfaceContext
  测试:
    Package: fr-web
    Filter: the_attach_payload_falls_back_to_the_listener_origin
  假设 fr-web 默认 surface-context（true）与显式 false
  当 构造 attach_payload
  那么 默认 payload.surfaceContext=true；设为 false 时为 false

场景: web-connection 以广告根注册 FR_WEB_URL
  测试:
    Package: fr-web-connection
    Filter: register_web_url_sends_the_contributor_envelope_to_builtin_tools
  假设 scripted host 捕获 require 并答 {registered:true}
  当 fr-web-connection 注册 http://127.0.0.1:3080
  那么 调 builtin-tools#METHOD_REGISTER_ENV_CONTRIBUTOR，载荷 name=web-runtime、variables.FR_WEB_URL.description 非空、values.FR_WEB_URL=该广告根；非确认应答失败

场景: builtin-tools contributor 信封注册与去重
  测试:
    Package: fr-tools-builtin
    Filter: static_wire_contributor_registers_and_enforces_duplicates
  假设 ShellEnvRegistry 空
  当 StaticContributor::from_wire 注册 web-runtime 后 collect；另重复注册与未声明值
  那么 FR_WEB_URL=value 出现在快照；重复 name 拒绝；未声明 value 解码拒绝

## Questions

- [x] RESOLVED: 旗标传输路径——fr 的 `!!js` 不能读服务，故 activation 期解析后覆盖行配置（PRD 19.2 条 77，用户 2026-11-28 裁决）。
- [x] RESOLVED: URL 行方向——提供方 emit + 消费方 listen（PRD 19.2 条 78）；入口自身 require 会闭成 reentrancy_cycle。
- [x] RESOLVED: `FR_WEB_URL` 模型 shell 注册——registry 无跨插件面，本期如实不接线，seam 预留，记 PRD 19.2 条 78 尾句。
