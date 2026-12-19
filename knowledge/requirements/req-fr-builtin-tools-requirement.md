---
kind: requirement
id: REQ-FR-BUILTIN-TOOLS
title: "内置工具集"
status: accepted
liveness: auto
tags: [builtin-tools, tools]
---

## Problem

内置工具是模型能力面。全部工具的参数级 schema 以 dsh docs/tool-catalog.md 为权威，需以生成式文档防漂移；plugin_market 明确不做。

## Requirements

- [REQ-FR-BUILTIN-TOOLS-1] 第 17 节工具全集 MUST 实现：shell（bash、pwsh、persistent bash/pwsh，persistent 经 preset scoped 挂载且 minimal 默认）；文件（read、write、edit、read_image、glob、grep、str_replace_editor opt-in）；web（web_search、web_fetch）；任务状态（todo_write、create_goal/get_goal/update_goal、job_kill/job_list/job_output、schedule_create/delete/list/update）；交互（ask_user_question、exit_plan_mode）；会话查询（session_search、session_trace、session_event_read、session_event_search、session_event_trace）；PTY 六件套（terminal_open/read/send/signal/list/close，默认随 fr-tools-builtin 注册，`enable-run-in-background`/`max-result-bytes` 行配置驱动）；技能（skill、load_workspace_dependencies）；代码智能（lsp）；目录（working_directory）；内省管理（cordis_inspect_list、cordis_inspect_query、plugin_manager）。
- [REQ-FR-BUILTIN-TOOLS-2] 每个工具的参数级 schema MUST 对照 dsh docs/tool-catalog.md 冻结，并以生成脚本产出 fly-rafter 的 tool-catalog 供 diff 验证。
- [REQ-FR-BUILTIN-TOOLS-3] grep 工具 MUST 经内置 ripgrep 子进程（解析 PATH 上的 rg，`FR_RIPGREP` 可指认，打包期捆绑）；缺失时 grep 工具明确报错。
- [REQ-FR-BUILTIN-TOOLS-4] ask 类工具（ask_user_question 等）在 headless 下 MUST fail-closed。
- [REQ-FR-BUILTIN-TOOLS-5] MUST NOT 实现 plugin_market。
- [REQ-FR-BUILTIN-TOOLS-6] web_search 与 web_fetch MUST 支持 provider 可换（deepseek-official / exa / perplexity / http 适配位）。
- [REQ-FR-BUILTIN-TOOLS-7] attachments 服务面文件宿主路径选择子 MUST（2026-11-22 缺陷修复补遗，dsh attachment fileHostPath 对位）：`attachments` face 暴露 `METHOD_FILE_HOST_PATH`（fr-wire 方法号 9；既有 1-8 不动）——`{ref: FileAttachmentRef}` → `{path: string|null}`，返回存储根内该逐字文件对象的宿主路径（fr-attachment `LocalFileStore::file_host_path` 已有实现，本条款补 wire 暴露义务）；无效引用拒绝为 ATTACHMENT_NOT_FOUND 族错误（与 READ_FILE 同族）；owner 侧本地选择子以等值钉测绑定 fr-wire 表；消费者（provider adapter 投影链）经该选择子 + fs face `processPathFromHostPath` 完成 file 句柄文本路径解析（REQ-FR-LLM-14）。
- [REQ-FR-BUILTIN-TOOLS-8] ShellEnvRegistry 与 contributor 注册 MUST（PRD 19.2 条 25/143/144，2026-12-19）：五内置键 `FR_HOME`/`FR_SHELL`/`FR_SESSION_ID`/`FR_PROFILE`/`FR_PROFILE_DIR`；profile 对在 launcher 进程事实 `FR_PROFILE` 与 `FR_PROFILE_DIR` 均非空时成对出现在 collect 快照，缺席则保持缺席（`ShellEnvRegistry::with_launch_profile`）；contributor 注册拒绝族（空名/重复名/非法键/保留键/无描述/重复键/未声明值）文案逐字对齐 dsh shell-env；`builtin-tools` 服务增 `METHOD_REGISTER_ENV_CONTRIBUTOR=206`，载荷 `{name, variables:{key:{description}}, values:{key}}` 注册固定值 contributor（值必须已声明，重复/非法键由 registry 拒绝）。

## Scenarios

Rule: REQ-FR-BUILTIN-TOOLS-1 — 工具全集

场景: 注册表含第 17 节全部工具
  当 列举 ToolRegistry 时
  那么 含 shell、文件、web、任务状态、交互、会话查询、PTY、技能、lsp、working_directory 与内省管理的全部工具名

场景: terminal 六件套默认注册
  假设 默认装配 fr-tools-builtin
  当 列举注册工具与 section 时
  那么 terminal_open/terminal_read/terminal_send/terminal_signal/terminal_close/terminal_list 六者与 tool:pty section、terminal finalize listener 均注册

场景: terminal 行配置驱动后台与结果帽
  假设 fr-tools-builtin 配置 enable-run-in-background=false 且 max-result-bytes=96
  当 setup 后读取 terminal_send 执行与 render 面时
  那么 后台 terminal_send 被禁用且不调用 sendBackground，terminal render/finalize 截断到配置帽

场景: persistent shell 需 preset 挂载
  假设 standard/ptc/cordis preset 未包含 persistent-bash/persistent-pwsh 行
  当 编译这些 preset 的工具计划时
  那么 无持久 shell overlay 挂载，lsp 与 terminal_* 全局项被 managed allow 表遮蔽；minimal preset 经 scoped overlay 挂载持久 bash

场景: persistent shell 行配置驱动执行
  假设 fr-tools-builtin 配置 backend-type、timeout-ms、max-output-chars 与 description
  当 解析配置并执行持久 shell 时
  那么 配置值按 dsh 默认/约束解析并驱动 PTY spawn 类型、命令超时、输出截断与持久工具注册描述

Rule: REQ-FR-BUILTIN-TOOLS-2 — catalog 冻结与生成

场景: 工具 schema 与 catalog diff 为空
  假设 以生成脚本从真实装配产出 tool-catalog
  当 与冻结的参数表比对时
  那么 比对输出 diff 为空

Rule: REQ-FR-BUILTIN-TOOLS-3 — ripgrep 解析

场景: ripgrep 缺失明确报错
  假设 PATH 与 FR_RIPGREP 均无 rg
  当 调用 grep 工具时
  那么 返回明确错误而非静默降级

场景: FR_RIPGREP 指认生效
  假设 FR_RIPGREP 指向一个 rg 可执行文件
  当 调用 grep 工具时
  那么 使用该指认的 rg 执行并返回结果

Rule: REQ-FR-BUILTIN-TOOLS-7 — attachments 文件宿主路径选择子

场景: fileHostPath 返回存储路径
  假设 一个逐字文件对象已由 saveFile 提交（digest 内容寻址）
  当 以其 FileAttachmentRef require attachments 面 METHOD_FILE_HOST_PATH 时
  那么 回包 path 为存储根内该对象的真实宿主路径

场景: fileHostPath 无效引用拒绝
  假设 digest 与字节不对应的畸形引用
  当 require attachments 面 METHOD_FILE_HOST_PATH 时
  那么 拒绝为 ATTACHMENT_NOT_FOUND 族错误而非回空路径

场景: fileHostPath 方法号与 fr-wire 表等值
  假设 fr-attachment 本地选择子常量
  当 与 fr-wire services 表 METHOD_FILE_HOST_PATH 比对时
  那么 两值等值（等值钉测绑定）

Rule: REQ-FR-BUILTIN-TOOLS-8 — ShellEnvRegistry 与 contributor 注册

场景: profile 进程事实进入模型 shell 环境
  假设 以 profile 事实（web / /profiles/web）构造 ShellEnvRegistry，或无事实构造
  当 collect
  那么 有事实时快照含 FR_HOME/FR_PROFILE/FR_PROFILE_DIR/FR_SESSION_ID/FR_SHELL 五键；无事实时保持 FR_HOME/FR_SESSION_ID/FR_SHELL

场景: contributor 信封注册与拒绝
  假设 空 ShellEnvRegistry
  当 StaticContributor::from_wire(web-runtime 信封) 后 register 再 collect；另尝试重复 name 与未声明 value
  那么 FR_WEB_URL=value 出现在快照；重复 name 拒绝；未声明 value 解码拒绝

Rule: REQ-FR-BUILTIN-TOOLS-4 — ask 类 fail-closed

场景: headless 下 ask 工具 fail-closed
  假设 headless 形态调用 ask_user_question
  当 工具执行时
  那么 fail-closed 返回，模型收到拒绝结果

Rule: REQ-FR-BUILTIN-TOOLS-5 — 无 plugin_market

场景: 注册表不含 plugin_market
  当 列举全部工具与插件名时
  那么 列举输出中不存在 plugin_market

Rule: REQ-FR-BUILTIN-TOOLS-6 — web provider 适配位

场景: web_search provider 可切换
  假设 web 搜索 provider 配置为 exa
  当 调用 web_search 时
  那么 请求经 exa 适配位发出并返回响应

Rule: REQ-FR-BUILTIN-TOOLS-1 — str_replace_editor opt-in

场景: 替代编辑器默认不装配
  假设 未启用 str_replace_editor 配置
  当 列举默认装配工具时
  那么 列举输出无 str_replace_editor

Rule: REQ-FR-BUILTIN-TOOLS-1 — 后台作业与 todo 状态

场景: run_in_background 产生可管理作业
  假设 bash 以 run_in_background 执行
  当 作业运行时
  那么 job_list 输出可见、job_output 可读、job_kill 可返回终止结果

场景: todo 状态流转校验
  假设 todo 列表含 pending、in_progress 与 completed 项
  当 todo_write 提交状态变更时
  那么 非法流转返回错误被拒，合法流转写入文件

Rule: REQ-FR-BUILTIN-TOOLS-1 — 工具目录逐行枚举（catalog 生成）

场景: bash 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 bash 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 terminal

场景: bash 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: bash 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 bash 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: bash 参数 description 形状
  假设 工具 bash 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [description:string:req（主动语态 5-10 词，置于 command 前）] 的名称与类型按目录行实现

场景: bash 参数 description 约束
  假设 工具 bash 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [description:string:req（主动语态 5-10 词，置于 command 前）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: bash 参数 command 形状
  假设 工具 bash 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [command:string:req（bash -c 命令）] 的名称与类型按目录行实现

场景: bash 参数 command 约束
  假设 工具 bash 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [command:string:req（bash -c 命令）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: bash 参数 timeoutMs 形状
  假设 工具 bash 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [timeoutMs:number:opt（执行器施加默认与上限；到期转后台 job 而非杀死）] 的名称与类型按目录行实现

场景: bash 参数 timeoutMs 约束
  假设 工具 bash 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [timeoutMs:number:opt（执行器施加默认与上限；到期转后台 job 而非杀死）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: bash 参数 workdir 形状
  假设 工具 bash 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [workdir:string:opt（默认会话工作目录）] 的名称与类型按目录行实现

场景: bash 参数 workdir 约束
  假设 工具 bash 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [workdir:string:opt（默认会话工作目录）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: bash 参数 run_in_background 形状
  假设 工具 bash 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [run_in_background:boolean:opt（无 job registry 或 enableRunInBackground:false 时不注册）] 的名称与类型按目录行实现

场景: bash 参数 run_in_background 约束
  假设 工具 bash 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [run_in_background:boolean:opt（无 job registry 或 enableRunInBackground:false 时不注册）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: bash 行为 1
  假设 工具 bash 执行时
  当 达到触发条件时
那么 每次调用全新 shell，勿用 cd 传 workdir；DSH_* 暴露 harness 事实；长输出截尾、完整输出落盘报路径；删除/移动前校验解析后绝对路径；未设变量展开为空串用 ${VAR:?} 防护；沙箱拒绝报 [sandbox: file access denied under <mode，且工具返回与事件记录可核对

场景: pwsh 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 pwsh 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 terminal

场景: pwsh 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: pwsh 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 pwsh 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: pwsh 行为 1
  假设 工具 pwsh 执行时
  当 达到触发条件时
那么 pwsh -Command 方言，每次新进程无持久 PTY；C:\ 原生路径与 $env:NAME；Windows 强杀 [exit code: 1] 视为中断；勿赋值 $HOME 等自动变量；mirror bash 但无沙箱控制，且工具返回与事件记录可核对

场景: persistent-bash 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 persistent bash 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 terminal

场景: persistent-bash 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: persistent-bash 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 persistent bash 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: persistent-bash 参数 command 形状
  假设 工具 persistent bash 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [command:string:req] 的名称与类型按目录行实现

场景: persistent-bash 参数 command 约束
  假设 工具 persistent bash 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [command:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: persistent-bash 行为 1
  假设 工具 persistent bash 执行时
  当 达到触发条件时
那么 owner 隔离持久 PTY，cwd/env 跨调用保持；config backendType 默认 shell、timeoutMs 300000、maxOutputChars 16000，且工具返回与事件记录可核对

场景: persistent-pwsh 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 persistent pwsh 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 terminal

场景: persistent-pwsh 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: persistent-pwsh 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 persistent pwsh 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: read 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 read 的声明时
那么 读取声明返回 executionMode 为 parallel（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

场景: read 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: read 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 read 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: read 参数 file_path 形状
  假设 工具 read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [file_path:string:req] 的名称与类型按目录行实现

场景: read 参数 file_path 约束
  假设 工具 read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [file_path:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: read 参数 offset 形状
  假设 工具 read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [offset:number:opt:1（1-based 起始行）] 的名称与类型按目录行实现

场景: read 参数 offset 约束
  假设 工具 read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [offset:number:opt:1（1-based 起始行）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: read 参数 limit 形状
  假设 工具 read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [limit:number:opt:2000（最大行数）] 的名称与类型按目录行实现

场景: read 参数 limit 约束
  假设 工具 read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [limit:number:opt:2000（最大行数）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: read 行为 1
  假设 工具 read 执行时
  当 达到触发条件时
那么 返回行号内容；config readLimit（默认兼上限）/readMaxLineLength/readMaxBytes/readStreamMinSize（超限转流）；presence/absence 发 fs/observed，且工具返回与事件记录可核对

场景: read_image 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 read_image 的声明时
那么 读取声明返回 executionMode 为 parallel（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: read_image 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: read_image 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 read_image 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: read_image 参数 file_path 形状
  假设 工具 read_image 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [file_path:string:req] 的名称与类型按目录行实现

场景: read_image 参数 file_path 约束
  假设 工具 read_image 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [file_path:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: read_image 行为 1
  假设 工具 read_image 执行时
  当 达到触发条件时
那么 PNG/JPEG/WebP/GIF 返回图像本体，大图自动缩；无 ctx.attachments 不注册；仅精确路由模型声明 image input 才执行否则拒绝，且工具返回与事件记录可核对

场景: write 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 write 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 diff

场景: write 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: write 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 write 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: write 参数 file_path 形状
  假设 工具 write 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [file_path:string:req（先于 content）] 的名称与类型按目录行实现

场景: write 参数 file_path 约束
  假设 工具 write 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [file_path:string:req（先于 content）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: write 参数 content 形状
  假设 工具 write 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [content:string:req（完整 UTF-8）] 的名称与类型按目录行实现

场景: write 参数 content 约束
  假设 工具 write 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [content:string:req（完整 UTF-8）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: write 行为 1
  假设 工具 write 执行时
  当 达到触发条件时
那么 创建或整文件替换；发 fs/write-intent；read-before-write 由 fs-observation-policy 施加，且工具返回与事件记录可核对

场景: edit 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 edit 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 diff

场景: edit 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: edit 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 edit 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: edit 参数 file_path 形状
  假设 工具 edit 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [file_path:string:req（先于 old/new）] 的名称与类型按目录行实现

场景: edit 参数 file_path 约束
  假设 工具 edit 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [file_path:string:req（先于 old/new）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: edit 参数 old_string 形状
  假设 工具 edit 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [old_string:string:req] 的名称与类型按目录行实现

场景: edit 参数 old_string 约束
  假设 工具 edit 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [old_string:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: edit 参数 new_string 形状
  假设 工具 edit 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [new_string:string:req（空串即删除）] 的名称与类型按目录行实现

场景: edit 参数 new_string 约束
  假设 工具 edit 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [new_string:string:req（空串即删除）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: edit 参数 replace_all 形状
  假设 工具 edit 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [replace_all:boolean:opt:false（false 时 old_string 须恰好出现一次）] 的名称与类型按目录行实现

场景: edit 参数 replace_all 约束
  假设 工具 edit 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [replace_all:boolean:opt:false（false 时 old_string 须恰好出现一次）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: edit 行为 1
  假设 工具 edit 执行时
  当 达到触发条件时
那么 UTF-8 字面替换；发 fs/edit-intent；read-before-write 同 write，且工具返回与事件记录可核对

场景: glob 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 glob 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 search

场景: glob 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: glob 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 glob 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: glob 参数 pattern 形状
  假设 工具 glob 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [pattern:string:req（无分隔符按任意深度 basename 匹配，带分隔符锚定深度）] 的名称与类型按目录行实现

场景: glob 参数 pattern 约束
  假设 工具 glob 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [pattern:string:req（无分隔符按任意深度 basename 匹配，带分隔符锚定深度）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: glob 参数 path 形状
  假设 工具 glob 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [path:string:opt（默认会话工作目录）] 的名称与类型按目录行实现

场景: glob 参数 path 约束
  假设 工具 glob 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [path:string:opt（默认会话工作目录）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: glob 行为 1
  假设 工具 glob 执行时
  当 达到触发条件时
那么 打包 ripgrep 经 ctx.subprocess 前台运行（永不后台 job、无 host rg 依赖、无 shell 层）；返回 ≤100 路径按 mtime 序；超限按 sampleOverCapGlobResults 顶层采样并报完整列表保存位置（spill 落盘），且工具返回与事件记录可核对

场景: grep 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 grep 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 search

场景: grep 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: grep 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 grep 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: grep 参数 pattern 形状
  假设 工具 grep 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [pattern:string:req（ripgrep 正则）] 的名称与类型按目录行实现

场景: grep 参数 pattern 约束
  假设 工具 grep 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [pattern:string:req（ripgrep 正则）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: grep 参数 path 形状
  假设 工具 grep 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [path:string:opt] 的名称与类型按目录行实现

场景: grep 参数 path 约束
  假设 工具 grep 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [path:string:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: grep 参数 include 形状
  假设 工具 grep 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [include:string:opt（单 glob，不支持否定）] 的名称与类型按目录行实现

场景: grep 参数 include 约束
  假设 工具 grep 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [include:string:opt（单 glob，不支持否定）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: grep 行为 1
  假设 工具 grep 执行时
  当 达到触发条件时
那么 匹配行+行号按文件分组 ≤250 匹配；超限报完整列表位置；config globMaxResults/grepMaxMatches/grepMaxLineBytes/searchMetaMaxBytes/rawOutputMaxBytes（溢出 SEARCH_RAW_OUTPUT_OVERFLOW，且工具返回与事件记录可核对

场景: str_replace_editor 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 str_replace_editor 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 diff(str_replace/create)+generic(view)

场景: str_replace_editor 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: str_replace_editor 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 str_replace_editor 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: str_replace_editor 参数 command 形状
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [command:string:req:enum[view|create|str_replace|insert]] 的名称与类型按目录行实现

场景: str_replace_editor 参数 command 约束
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [command:string:req:enum[view|create|str_replace|insert]] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: str_replace_editor 参数 path 形状
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [path:string:req（绝对路径）] 的名称与类型按目录行实现

场景: str_replace_editor 参数 path 约束
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [path:string:req（绝对路径）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: str_replace_editor 参数 file_text 形状
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [file_text:string|null:opt（create 必填，已存在不可 create）] 的名称与类型按目录行实现

场景: str_replace_editor 参数 file_text 约束
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [file_text:string|null:opt（create 必填，已存在不可 create）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: str_replace_editor 参数 insert_line 形状
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [insert_line:integer|null:opt（insert 必填）] 的名称与类型按目录行实现

场景: str_replace_editor 参数 insert_line 约束
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [insert_line:integer|null:opt（insert 必填）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: str_replace_editor 参数 new_str 形状
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [new_str:string|null:opt（str_replace 可选=删除，insert 必填）] 的名称与类型按目录行实现

场景: str_replace_editor 参数 new_str 约束
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [new_str:string|null:opt（str_replace 可选=删除，insert 必填）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: str_replace_editor 参数 old_str 形状
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [old_str:string|null:opt（str_replace 必填，须唯一匹配否则不替换）] 的名称与类型按目录行实现

场景: str_replace_editor 参数 old_str 约束
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [old_str:string|null:opt（str_replace 必填，须唯一匹配否则不替换）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: str_replace_editor 参数 view_range 形状
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [view_range:array<integer>|null:opt（1-based，[start,-1] 到末尾）] 的名称与类型按目录行实现

场景: str_replace_editor 参数 view_range 约束
  假设 工具 str_replace_editor 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [view_range:array<integer>|null:opt（1-based，[start,-1] 到末尾）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: str_replace_editor 行为 1
  假设 工具 str_replace_editor 执行时
  当 达到触发条件时
那么 view=cat -n；目录 view 列非隐藏两层；长输出截断标 <response clipped>；未用命令的 null 占位视为省略，且工具返回与事件记录可核对

场景: web_search 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 web_search 的声明时
那么 读取声明返回 executionMode 为 parallel（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 search+web

场景: web_search 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: web_search 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 web_search 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: web_search 参数 queries 形状
  假设 工具 web_search 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [queries:array<string>:req（1-4 条，结果合并）] 的名称与类型按目录行实现

场景: web_search 参数 queries 约束
  假设 工具 web_search 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [queries:array<string>:req（1-4 条，结果合并）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: web_search 行为 1
  假设 工具 web_search 执行时
  当 达到触发条件时
那么 可选摘要答案+源 URL 列表；config searchTimeoutMs 30000、searchMaxQueries/searchMaxResults 上限；后端 deepseek/exa/perplexity，且工具返回与事件记录可核对

场景: web_fetch 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 web_fetch 的声明时
那么 读取声明返回 executionMode 为 parallel（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 fetch+web

场景: web_fetch 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: web_fetch 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 web_fetch 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: web_fetch 参数 url 形状
  假设 工具 web_fetch 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [url:string:req（HTTP(S)）] 的名称与类型按目录行实现

场景: web_fetch 参数 url 约束
  假设 工具 web_fetch 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [url:string:req（HTTP(S)）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: web_fetch 行为 1
  假设 工具 web_fetch 执行时
  当 达到触发条件时
那么 解码为文本；config fetchTimeoutMs 30000、fetchMaxOutputChars 200000、search/fetch 注册开关默认 true，且工具返回与事件记录可核对

场景: todo_write 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 todo_write 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 other

场景: todo_write 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: todo_write 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 todo_write 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: todo_write 参数 todos 形状
  假设 工具 todo_write 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [todos:array<object>:req（完整表替换）] 的名称与类型按目录行实现

场景: todo_write 参数 todos 约束
  假设 工具 todo_write 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [todos:array<object>:req（完整表替换）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: todo_write 参数 todos[].content 形状
  假设 工具 todo_write 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [todos[].content:string:req] 的名称与类型按目录行实现

场景: todo_write 参数 todos[].content 约束
  假设 工具 todo_write 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [todos[].content:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: todo_write 参数 todos[].status 形状
  假设 工具 todo_write 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [todos[].status:string:req:enum[pending|in_progress|completed]] 的名称与类型按目录行实现

场景: todo_write 参数 todos[].status 约束
  假设 工具 todo_write 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [todos[].status:string:req:enum[pending|in_progress|completed]] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: todo_write 行为 1
  假设 工具 todo_write 执行时
  当 达到触发条件时
那么 session 持有状态；并行工作可多个 in_progress（allowParallelInProgress:true），false 则恰一活跃且多标拒绝，且工具返回与事件记录可核对

场景: create_goal 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 create_goal 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 other

场景: create_goal 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: create_goal 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 create_goal 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: create_goal 参数 objective 形状
  假设 工具 create_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [objective:string:req（直接人类请求推断的长时目标）] 的名称与类型按目录行实现

场景: create_goal 参数 objective 约束
  假设 工具 create_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [objective:string:req（直接人类请求推断的长时目标）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: create_goal 参数 max_goal_rounds 形状
  假设 工具 create_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [max_goal_rounds:number:opt（正安全整数）] 的名称与类型按目录行实现

场景: create_goal 参数 max_goal_rounds 约束
  假设 工具 create_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [max_goal_rounds:number:opt（正安全整数）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: create_goal 行为 1
  假设 工具 create_goal 执行时
  当 达到触发条件时
那么 跨自动续轮；仅长时目标，且工具返回与事件记录可核对

场景: get_goal 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 get_goal 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

场景: get_goal 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: get_goal 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 get_goal 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: get_goal 行为 1
  假设 工具 get_goal 执行时
  当 达到触发条件时
那么 读当前 goal 含 id/revision，且工具返回与事件记录可核对

场景: update_goal 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 update_goal 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: update_goal 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: update_goal 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 update_goal 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: update_goal 参数 goal_id 形状
  假设 工具 update_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [goal_id:string:req] 的名称与类型按目录行实现

场景: update_goal 参数 goal_id 约束
  假设 工具 update_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [goal_id:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: update_goal 参数 revision 形状
  假设 工具 update_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [revision:number:req（精确正 revision）] 的名称与类型按目录行实现

场景: update_goal 参数 revision 约束
  假设 工具 update_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [revision:number:req（精确正 revision）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: update_goal 参数 action 形状
  假设 工具 update_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [action:string:req:enum[edit|pause|resume|complete|blocked]] 的名称与类型按目录行实现

场景: update_goal 参数 action 约束
  假设 工具 update_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [action:string:req:enum[edit|pause|resume|complete|blocked]] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: update_goal 参数 objective 形状
  假设 工具 update_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [objective:string:opt（仅 edit）] 的名称与类型按目录行实现

场景: update_goal 参数 objective 约束
  假设 工具 update_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [objective:string:opt（仅 edit）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: update_goal 参数 max_goal_rounds 形状
  假设 工具 update_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [max_goal_rounds:number:opt（仅 edit）] 的名称与类型按目录行实现

场景: update_goal 参数 max_goal_rounds 约束
  假设 工具 update_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [max_goal_rounds:number:opt（仅 edit）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: update_goal 参数 blocked_reason 形状
  假设 工具 update_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [blocked_reason:string:opt（仅 blocked 必填）] 的名称与类型按目录行实现

场景: update_goal 参数 blocked_reason 约束
  假设 工具 update_goal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [blocked_reason:string:opt（仅 blocked 必填）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: update_goal 行为 1
  假设 工具 update_goal 执行时
  当 达到触发条件时
那么 edit/pause/resume 需直接人类 root 权威；blocked 在最小轮前被拒（blockedAfterConsecutiveRounds 默认 3），且工具返回与事件记录可核对

场景: job_kill 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 job_kill 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 execute

场景: job_kill 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: job_kill 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 job_kill 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: job_kill 参数 job_id 形状
  假设 工具 job_kill 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [job_id:string:req] 的名称与类型按目录行实现

场景: job_kill 参数 job_id 约束
  假设 工具 job_kill 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [job_id:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: job_kill 参数 reason 形状
  假设 工具 job_kill 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [reason:string:opt（入日志并转发）] 的名称与类型按目录行实现

场景: job_kill 参数 reason 约束
  假设 工具 job_kill 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [reason:string:opt（入日志并转发）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: job_list 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 job_list 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

场景: job_list 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: job_list 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 job_list 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: job_list 行为 1
  假设 工具 job_list 执行时
  当 达到触发条件时
那么 列 running+finished 的 id/kind/status，且工具返回与事件记录可核对

场景: job_output 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 job_output 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

场景: job_output 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: job_output 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 job_output 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: job_output 参数 job_id 形状
  假设 工具 job_output 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [job_id:string:req] 的名称与类型按目录行实现

场景: job_output 参数 job_id 约束
  假设 工具 job_output 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [job_id:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: job_output 参数 wait 形状
  假设 工具 job_output 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [wait:boolean:opt:false] 的名称与类型按目录行实现

场景: job_output 参数 wait 约束
  假设 工具 job_output 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [wait:boolean:opt:false] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: job_output 参数 timeout_ms 形状
  假设 工具 job_output 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [timeout_ms:number:opt（默认 30s，钳至 maxWaitTimeoutMs 10min）] 的名称与类型按目录行实现

场景: job_output 参数 timeout_ms 约束
  假设 工具 job_output 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [timeout_ms:number:opt（默认 30s，钳至 maxWaitTimeoutMs 10min）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: job_output 行为 1
  假设 工具 job_output 执行时
  当 达到触发条件时
那么 流式增量读取；wait 超时留 job 运行，且工具返回与事件记录可核对

场景: schedule_create 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 schedule_create 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 other

场景: schedule_create 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: schedule_create 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 schedule_create 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: schedule_create 参数 prompt 形状
  假设 工具 schedule_create 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [prompt:string:req] 的名称与类型按目录行实现

场景: schedule_create 参数 prompt 约束
  假设 工具 schedule_create 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [prompt:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: schedule_create 参数 title 形状
  假设 工具 schedule_create 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [title:string:req（≤120 字符规则）] 的名称与类型按目录行实现

场景: schedule_create 参数 title 约束
  假设 工具 schedule_create 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [title:string:req（≤120 字符规则）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: schedule_create 行为 1
  假设 工具 schedule_create 执行时
  当 达到触发条件时
那么 时区 UTC 或 IANA；不存在本地时刻跳过、重复取较早；宕机后循环提醒只补最近一次；管理走 storage domain，且工具返回与事件记录可核对

场景: schedule_delete 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 schedule_delete 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: schedule_delete 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: schedule_delete 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 schedule_delete 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: schedule_delete 参数 id 形状
  假设 工具 schedule_delete 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [id:string:req] 的名称与类型按目录行实现

场景: schedule_delete 参数 id 约束
  假设 工具 schedule_delete 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [id:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: schedule_delete 行为 1
  假设 工具 schedule_delete 执行时
  当 达到触发条件时
那么 活动/非活动均可删，不撤回已入队，且工具返回与事件记录可核对

场景: schedule_list 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 schedule_list 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

场景: schedule_list 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: schedule_list 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 schedule_list 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: schedule_list 行为 1
  假设 工具 schedule_list 执行时
  当 达到触发条件时
那么 列当前 session 活动提醒，且工具返回与事件记录可核对

场景: schedule_update 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 schedule_update 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: schedule_update 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: schedule_update 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 schedule_update 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: schedule_update 参数 id 形状
  假设 工具 schedule_update 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [id:string:req] 的名称与类型按目录行实现

场景: schedule_update 参数 id 约束
  假设 工具 schedule_update 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [id:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: schedule_update 行为 1
  假设 工具 schedule_update 执行时
  当 达到触发条件时
那么 原地改保留 id；改相对延迟须新建；every_seconds 改动按保存时刻重对齐，且工具返回与事件记录可核对

场景: ask_user_question 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 ask_user_question 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: ask_user_question 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: ask_user_question 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 ask_user_question 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: ask_user_question 参数 questions 形状
  假设 工具 ask_user_question 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [questions:array<object>:req（[].id:req 稳定 id、[].question:req、[].header:opt、[].options:opt（label 必填+description；推荐首位加 (Recommended)）、[].multi_select:opt:false）] 的名称与类型按目录行实现

场景: ask_user_question 参数 questions 约束
  假设 工具 ask_user_question 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [questions:array<object>:req（[].id:req 稳定 id、[].question:req、[].header:opt、[].options:opt（label 必填+description；推荐首位加 (Recommended)）、[].multi_select:opt:false）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: ask_user_question 行为 1
  假设 工具 ask_user_question 执行时
  当 达到触发条件时
那么 默认阻塞等回答；config mode:timed 启用超时+pending result（timeout 默认 120s，-1 无限阻塞），且工具返回与事件记录可核对

场景: exit_plan_mode 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 exit_plan_mode 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: exit_plan_mode 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: exit_plan_mode 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 exit_plan_mode 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: exit_plan_mode 参数 plan 形状
  假设 工具 exit_plan_mode 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [plan:string:req（完整 markdown，# 标题开头）] 的名称与类型按目录行实现

场景: exit_plan_mode 参数 plan 约束
  假设 工具 exit_plan_mode 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [plan:string:req（完整 markdown，# 标题开头）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: exit_plan_mode 行为 1
  假设 工具 exit_plan_mode 执行时
  当 达到触发条件时
那么 schema 常驻防 churn；plan 外 execute 拒绝；plan 内经 user-questions 呈批 approve/继续规划；批准在 step 边界记录 inactive，且工具返回与事件记录可核对

场景: run_code 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 run_code 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic（PTC）

场景: run_code 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: run_code 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
  那么 注册表输出中工具 run_code 的说明 section 为 tools:ptc-only、order 800（dsh PTC_ONLY 真值，非 1000-3000 通用带）、文本 PTC_ONLY_INSTRUCTION 逐字（2026-11-08 用户裁决 A，dsh system-prompt/src/index.ts:136 + tools/src/index.ts:859-861 三锚）

场景: run_code 参数 code 形状
  假设 工具 run_code 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [code:string:req（TypeScript 程序）] 的名称与类型按目录行实现

场景: run_code 参数 code 约束
  假设 工具 run_code 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [code:string:req（TypeScript 程序）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: run_code 参数 description 形状
  假设 工具 run_code 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [description:string:req（5-10 词）] 的名称与类型按目录行实现

场景: run_code 参数 description 约束
  假设 工具 run_code 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [description:string:req（5-10 词）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: run_code 参数 timeoutMs 形状
  假设 工具 run_code 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [timeoutMs:number:opt（正数，受部署上限封顶）] 的名称与类型按目录行实现

场景: run_code 参数 timeoutMs 约束
  假设 工具 run_code 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [timeoutMs:number:opt（正数，受部署上限封顶）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: run_code 参数 sandbox_permissions 形状
  假设 工具 run_code 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [sandbox_permissions:string:opt:enum[工作区写模式|danger-full-access]] 的名称与类型按目录行实现

场景: run_code 参数 sandbox_permissions 约束
  假设 工具 run_code 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [sandbox_permissions:string:opt:enum[工作区写模式|danger-full-access]] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: run_code 参数 justification 形状
  假设 工具 run_code 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [justification:string:opt（用户当前请求语言）] 的名称与类型按目录行实现

场景: run_code 参数 justification 约束
  假设 工具 run_code 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [justification:string:opt（用户当前请求语言）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: run_code 行为 1
  假设 工具 run_code 执行时
  当 达到触发条件时
那么 mode:ptc 保留传输不可过滤；子调用经完整 guarded pipeline；并发安全子调用重叠至 maxParallelSubCalls（默认 10，1=串行）；图片型子工具结果 run 后附加，且工具返回与事件记录可核对

场景: session_search 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 session_search 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 search

场景: session_search 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: session_search 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 session_search 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: session_search 参数 query 形状
  假设 工具 session_search 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [query:string:req] 的名称与类型按目录行实现

场景: session_search 参数 query 约束
  假设 工具 session_search 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [query:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: session_search 参数 availability 形状
  假设 工具 session_search 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [availability:enum[live|persisted]:opt（至少一选）] 的名称与类型按目录行实现

场景: session_search 参数 availability 约束
  假设 工具 session_search 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [availability:enum[live|persisted]:opt（至少一选）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: session_search 行为 1
  假设 工具 session_search 执行时
  当 达到触发条件时
那么 跨工作区搜索先前会话每会话返回最强匹配；config maxSearchResults 100、searchTimeoutMs 30000，且工具返回与事件记录可核对

场景: session_trace 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 session_trace 的声明时
那么 读取声明返回 executionMode 为 parallel（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: session_trace 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: session_trace 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 session_trace 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: session_trace 参数 session_id 形状
  假设 工具 session_trace 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [session_id:opt（省略当前）] 的名称与类型按目录行实现

场景: session_trace 参数 session_id 约束
  假设 工具 session_trace 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [session_id:opt（省略当前）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: session_trace 行为 1
  假设 工具 session_trace 执行时
  当 达到触发条件时
那么 读授权谱系，且工具返回与事件记录可核对

场景: session_event_read 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 session_event_read 的声明时
那么 读取声明返回 executionMode 为 parallel（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: session_event_read 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: session_event_read 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 session_event_read 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: session_event_read 参数 seq 形状
  假设 工具 session_event_read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [seq:integer:req] 的名称与类型按目录行实现

场景: session_event_read 参数 seq 约束
  假设 工具 session_event_read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [seq:integer:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: session_event_read 参数 session_id 形状
  假设 工具 session_event_read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [session_id:opt] 的名称与类型按目录行实现

场景: session_event_read 参数 session_id 约束
  假设 工具 session_event_read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [session_id:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: session_event_search 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 session_event_search 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 search

场景: session_event_search 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: session_event_search 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 session_event_search 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: session_event_search 参数 query 形状
  假设 工具 session_event_search 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [query:string:req] 的名称与类型按目录行实现

场景: session_event_search 参数 query 约束
  假设 工具 session_event_search 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [query:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: session_event_search 行为 1
  假设 工具 session_event_search 执行时
  当 达到触发条件时
那么 排除执行本调用的 step，且工具返回与事件记录可核对

场景: session_event_trace 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 session_event_trace 的声明时
那么 读取声明返回 executionMode 为 parallel（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: session_event_trace 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: session_event_trace 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 session_event_trace 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: session_event_trace 参数 seq 形状
  假设 工具 session_event_trace 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [seq:integer:req] 的名称与类型按目录行实现

场景: session_event_trace 参数 seq 约束
  假设 工具 session_event_trace 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [seq:integer:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: session_event_trace 参数 session_id 形状
  假设 工具 session_event_trace 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [session_id:opt] 的名称与类型按目录行实现

场景: session_event_trace 参数 session_id 约束
  假设 工具 session_event_trace 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [session_id:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: session_event_trace 行为 1
  假设 工具 session_event_trace 执行时
  当 达到触发条件时
那么 读直接替换与关系，且工具返回与事件记录可核对

场景: terminal_open 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 terminal_open 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 execute

场景: terminal_open 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: terminal_open 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 terminal_open 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: terminal_open 参数 type 形状
  假设 工具 terminal_open 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [type:string:req（通常 shell）] 的名称与类型按目录行实现

场景: terminal_open 参数 type 约束
  假设 工具 terminal_open 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [type:string:req（通常 shell）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: terminal_open 参数 name 形状
  假设 工具 terminal_open 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [name:opt] 的名称与类型按目录行实现

场景: terminal_open 参数 name 约束
  假设 工具 terminal_open 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [name:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: terminal_open 参数 cwd 形状
  假设 工具 terminal_open 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [cwd:opt（非绝对按 Session 目录解析）] 的名称与类型按目录行实现

场景: terminal_open 参数 cwd 约束
  假设 工具 terminal_open 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [cwd:opt（非绝对按 Session 目录解析）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: terminal_read 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 terminal_read 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: terminal_read 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: terminal_read 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 terminal_read 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: terminal_read 参数 sessionId 形状
  假设 工具 terminal_read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [sessionId:req] 的名称与类型按目录行实现

场景: terminal_read 参数 sessionId 约束
  假设 工具 terminal_read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [sessionId:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: terminal_read 参数 offset 形状
  假设 工具 terminal_read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [offset:opt:0] 的名称与类型按目录行实现

场景: terminal_read 参数 offset 约束
  假设 工具 terminal_read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [offset:opt:0] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: terminal_read 参数 count 形状
  假设 工具 terminal_read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [count:opt:500（后端封顶）] 的名称与类型按目录行实现

场景: terminal_read 参数 count 约束
  假设 工具 terminal_read 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [count:opt:500（后端封顶）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: terminal_send 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 terminal_send 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: terminal_send 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: terminal_send 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 terminal_send 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: terminal_send 参数 sessionId 形状
  假设 工具 terminal_send 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [sessionId:req] 的名称与类型按目录行实现

场景: terminal_send 参数 sessionId 约束
  假设 工具 terminal_send 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [sessionId:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: terminal_send 参数 text 形状
  假设 工具 terminal_send 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [text:string:req] 的名称与类型按目录行实现

场景: terminal_send 参数 text 约束
  假设 工具 terminal_send 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [text:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: terminal_send 参数 submit 形状
  假设 工具 terminal_send 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [submit:boolean:opt:true] 的名称与类型按目录行实现

场景: terminal_send 参数 submit 约束
  假设 工具 terminal_send 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [submit:boolean:opt:true] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: terminal_send 参数 run_in_background 形状
  假设 工具 terminal_send 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [run_in_background:opt（立即返回 job id）] 的名称与类型按目录行实现

场景: terminal_send 参数 run_in_background 约束
  假设 工具 terminal_send 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [run_in_background:opt（立即返回 job id）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: terminal_send 行为 1
  假设 工具 terminal_send 执行时
  当 达到触发条件时
那么 默认等 prompt/静默/超时/退出；后台经 ctx.jobs，且工具返回与事件记录可核对

场景: terminal_signal 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 terminal_signal 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 execute

场景: terminal_signal 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: terminal_signal 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 terminal_signal 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: terminal_signal 参数 sessionId 形状
  假设 工具 terminal_signal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [sessionId:req] 的名称与类型按目录行实现

场景: terminal_signal 参数 sessionId 约束
  假设 工具 terminal_signal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [sessionId:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: terminal_signal 参数 signal 形状
  假设 工具 terminal_signal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [signal:string:req:enum[SIGINT|SIGTERM|SIGKILL|SIGTSTP|SIGHUP]] 的名称与类型按目录行实现

场景: terminal_signal 参数 signal 约束
  假设 工具 terminal_signal 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [signal:string:req:enum[SIGINT|SIGTERM|SIGKILL|SIGTSTP|SIGHUP]] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: terminal_signal 行为 1
  假设 工具 terminal_signal 执行时
  当 达到触发条件时
那么 shell 目标 SIGKILL 被拒用 terminal_close，且工具返回与事件记录可核对

场景: terminal_list 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 terminal_list 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

场景: terminal_list 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: terminal_list 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 terminal_list 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: terminal_close 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 terminal_close 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 delete

场景: terminal_close 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: terminal_close 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 terminal_close 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: terminal_close 参数 sessionId 形状
  假设 工具 terminal_close 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [sessionId:req] 的名称与类型按目录行实现

场景: terminal_close 参数 sessionId 约束
  假设 工具 terminal_close 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [sessionId:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: terminal_close 行为 1
  假设 工具 terminal_close 执行时
  当 达到触发条件时
那么 等待 owned 进程树消亡，且工具返回与事件记录可核对

场景: skill 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 skill 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

场景: skill 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: skill 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 skill 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: skill 参数 name 形状
  假设 工具 skill 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [name:string:req（精确技能名）] 的名称与类型按目录行实现

场景: skill 参数 name 约束
  假设 工具 skill 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [name:string:req（精确技能名）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: load_workspace_dependencies 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 load_workspace_dependencies 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

场景: load_workspace_dependencies 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: load_workspace_dependencies 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工作区依赖加载工具的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: load_workspace_dependencies 行为 1
  假设 工具 load_workspace_dependencies 执行时
  当 达到触发条件时
那么 返回捆绑 Python+库路径与版本（numpy/pandas 等）；Node/pnpm 在 payload 提供时附上，且工具返回与事件记录可核对

场景: lsp 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 lsp 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: lsp 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: lsp 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 lsp 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: lsp 参数 operation 形状
  假设 工具 lsp 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [operation:string:req:enum[goToDefinition|findReferences|goToImplementation|hover]] 的名称与类型按目录行实现

场景: lsp 参数 operation 约束
  假设 工具 lsp 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [operation:string:req:enum[goToDefinition|findReferences|goToImplementation|hover]] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: lsp 行为 1
  假设 工具 lsp 执行时
  当 达到触发条件时
那么 无 provider 返回结构化 LSP_UNAVAILABLE 不改 schema；config maxLocations 100、maxResultChars 16000、timeoutMs 60000（即 60000 归属 lsp），且工具返回与事件记录可核对

场景: working_directory 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 working_directory 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: working_directory 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: working_directory 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 working_directory 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: working_directory 参数 cd 形状
  假设 工具 working_directory 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [cd:string:opt（省略读当前）] 的名称与类型按目录行实现

场景: working_directory 参数 cd 约束
  假设 工具 working_directory 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [cd:string:opt（省略读当前）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: working_directory 行为 1
  假设 工具 working_directory 执行时
  当 达到触发条件时
那么 shell 与运行进程保留自身目录；origin 元数据与权限根固定，且工具返回与事件记录可核对

场景: cordis_inspect_list 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 cordis_inspect_list 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: cordis_inspect_list 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: cordis_inspect_list 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 cordis_inspect_list 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: cordis_inspect_list 行为 1
  假设 工具 cordis_inspect_list 执行时
  当 达到触发条件时
那么 列全部 Inspect Provider；写/配插件前先调用，且工具返回与事件记录可核对

场景: cordis_inspect_query 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 cordis_inspect_query 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 read

场景: cordis_inspect_query 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: cordis_inspect_query 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 cordis_inspect_query 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: cordis_inspect_query 参数 platform 形状
  假设 工具 cordis_inspect_query 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [platform:string:req:enum[host|client]] 的名称与类型按目录行实现

场景: cordis_inspect_query 参数 platform 约束
  假设 工具 cordis_inspect_query 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [platform:string:req:enum[host|client]] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: cordis_inspect_query 参数 provider 形状
  假设 工具 cordis_inspect_query 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [provider:string:req（精确 ID）] 的名称与类型按目录行实现

场景: cordis_inspect_query 参数 provider 约束
  假设 工具 cordis_inspect_query 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [provider:string:req（精确 ID）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: cordis_inspect_query 参数 method 形状
  假设 工具 cordis_inspect_query 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [method:string:req（manifest 精确方法）] 的名称与类型按目录行实现

场景: cordis_inspect_query 参数 method 约束
  假设 工具 cordis_inspect_query 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [method:string:req（manifest 精确方法）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: cordis_inspect_query 参数 input 形状
  假设 工具 cordis_inspect_query 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [input:any:opt（满足 input schema）] 的名称与类型按目录行实现

场景: cordis_inspect_query 参数 input 约束
  假设 工具 cordis_inspect_query 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [input:any:opt（满足 input schema）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: plugin_manager 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 plugin_manager 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: plugin_manager 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: plugin_manager 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 plugin_manager 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: plugin_manager 参数 action 形状
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [action:string:req:enum[list_plugins|list_bundles|set_plugin|set_bundle|install_bundle|remove_bundle|list_version_exemptions|set_version_exemption]] 的名称与类型按目录行实现

场景: plugin_manager 参数 action 约束
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [action:string:req:enum[list_plugins|list_bundles|set_plugin|set_bundle|install_bundle|remove_bundle|list_version_exemptions|set_version_exemption]] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: plugin_manager 参数 target 形状
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [target:opt] 的名称与类型按目录行实现

场景: plugin_manager 参数 target 约束
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [target:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: plugin_manager 参数 enabled 形状
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [enabled:opt（set 必填）] 的名称与类型按目录行实现

场景: plugin_manager 参数 enabled 约束
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [enabled:opt（set 必填）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: plugin_manager 参数 runtimeVersion 形状
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [runtimeVersion:opt（精确版本）] 的名称与类型按目录行实现

场景: plugin_manager 参数 runtimeVersion 约束
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [runtimeVersion:opt（精确版本）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: plugin_manager 参数 acceptRisk 形状
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [acceptRisk:opt] 的名称与类型按目录行实现

场景: plugin_manager 参数 acceptRisk 约束
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [acceptRisk:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: plugin_manager 参数 approvedBuilds 形状
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [approvedBuilds:opt] 的名称与类型按目录行实现

场景: plugin_manager 参数 approvedBuilds 约束
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [approvedBuilds:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: plugin_manager 参数 registry 形状
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [registry:opt] 的名称与类型按目录行实现

场景: plugin_manager 参数 registry 约束
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [registry:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: plugin_manager 参数 offset 形状
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [offset:opt:0] 的名称与类型按目录行实现

场景: plugin_manager 参数 offset 约束
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [offset:opt:0] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: plugin_manager 参数 limit 形状
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [limit:opt:25（1..100）] 的名称与类型按目录行实现

场景: plugin_manager 参数 limit 约束
  假设 工具 plugin_manager 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [limit:opt:25（1..100）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: plugin_manager 行为 1
  假设 工具 plugin_manager 执行时
  当 达到触发条件时
那么 每动作需 danger-full-access 或本次批准；安装可执行允许的 build 脚本，且工具返回与事件记录可核对

场景: subagent 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 subagent 的声明时
那么 读取声明返回 executionMode 为 parallel（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: subagent 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: subagent 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 subagent 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: subagent 参数 description 形状
  假设 工具 subagent 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [description:string:req（3-5 词）] 的名称与类型按目录行实现

场景: subagent 参数 description 约束
  假设 工具 subagent 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [description:string:req（3-5 词）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: subagent 参数 prompt 形状
  假设 工具 subagent 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [prompt:string:req（自包含，child 不共享对话）] 的名称与类型按目录行实现

场景: subagent 参数 prompt 约束
  假设 工具 subagent 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [prompt:string:req（自包含，child 不共享对话）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: subagent 参数 cwd 形状
  假设 工具 subagent 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [cwd:opt（相对按当前，省略继承；双方后续变更互不影响）] 的名称与类型按目录行实现

场景: subagent 参数 cwd 约束
  假设 工具 subagent 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [cwd:opt（相对按当前，省略继承；双方后续变更互不影响）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: subagent 行为 1
  假设 工具 subagent 执行时
  当 达到触发条件时
那么 立即返回 child id 与通知；config provider 必填、maxDepth（0=禁委托或 provider-managed；省略读 Host 默认 1）、agentPreset/allowedAgentPresets（非空才暴露 agent_preset），且工具返回与事件记录可核对

场景: interrupt_agent 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 interrupt_agent 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: interrupt_agent 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: interrupt_agent 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 interrupt_agent 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: interrupt_agent 参数 agent_id 形状
  假设 工具 interrupt_agent 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [agent_id:string:req（直接子代或更深后代）] 的名称与类型按目录行实现

场景: interrupt_agent 参数 agent_id 约束
  假设 工具 interrupt_agent 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [agent_id:string:req（直接子代或更深后代）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: interrupt_agent 行为 1
  假设 工具 interrupt_agent 执行时
  当 达到触发条件时
那么 请求停止不等待；外部执行永久停止；其启动的 subagent 继续跑，且工具返回与事件记录可核对

场景: list_agents 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 list_agents 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: list_agents 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: list_agents 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 list_agents 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: list_agents 参数 scope 形状
  假设 工具 list_agents 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [scope:opt:enum[children|descendants]（descendants 深>1 仅可 interrupt）] 的名称与类型按目录行实现

场景: list_agents 参数 scope 约束
  假设 工具 list_agents 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [scope:opt:enum[children|descendants]（descendants 深>1 仅可 interrupt）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: send_message 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 send_message 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: send_message 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: send_message 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 send_message 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: send_message 参数 agent_id 形状
  假设 工具 send_message 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [agent_id:string:req] 的名称与类型按目录行实现

场景: send_message 参数 agent_id 约束
  假设 工具 send_message 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [agent_id:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: send_message 参数 message 形状
  假设 工具 send_message 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [message:string:req] 的名称与类型按目录行实现

场景: send_message 参数 message 约束
  假设 工具 send_message 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [message:string:req] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: send_message 行为 1
  假设 工具 send_message 执行时
  当 达到触发条件时
那么 工作中者最近 step 收到，空闲者开新轮；返回送达确认非答案，且工具返回与事件记录可核对

场景: list_subagent_models 调度与呈现
  假设 合约要求的行为已实现
  当 读取工具 list_subagent_models 的声明时
那么 读取声明返回 executionMode 为 exclusive（parallel 仅 isConcurrencySafe 严格 true，否则 fail-closed exclusive）且 presentation 族为 generic

场景: list_subagent_models 参数越界拒绝
  假设 提交违反该工具 schema 的参数
  当 校验运行时
  那么 校验失败返回结构化错误且不执行

场景: list_subagent_models 说明 section 注册
  假设 组装系统提示词时
  当 扫描 section 注册表
那么 注册表中出现工具 list_subagent_models 的说明 section，order 输出位于 1000-3000，文本从 catalog 逐字抽取

场景: list_subagent_models 参数 provider 形状
  假设 工具 list_subagent_models 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [provider:opt] 的名称与类型按目录行实现

场景: list_subagent_models 参数 provider 约束
  假设 工具 list_subagent_models 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [provider:opt] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: list_subagent_models 参数 model 形状
  假设 工具 list_subagent_models 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [model:opt（需 provider）] 的名称与类型按目录行实现

场景: list_subagent_models 参数 model 约束
  假设 工具 list_subagent_models 已注册
  当 校验 schema 时
那么 schema 输出中参数行 [model:opt（需 provider）] 的 required、默认值与枚举约束按目录行实现并冻结对照

场景: list_subagent_models 行为 1
  假设 工具 list_subagent_models 执行时
  当 达到触发条件时
那么 目录仅 advisory，且工具返回与事件记录可核对

## Dependencies

- REQ-FR-TOOLS
- REQ-FR-SANDBOX

## Source Trace

- doc/prd.md#17: 内置工具清单与关键语义；参数级 schema 权威来源 docs/tool-catalog.md
- doc/prd.md#22: ripgrep 分发对策
- confidence: high（清单级；参数级以 catalog 为权威）
- BUILTIN-TOOLS-7（2026-11-22 缺陷修复补遗）：dsh packages/attachment/attachment/src/index.ts fileHostPath + attachment-local storedFilePath；fr 侧 LocalFileStore::file_host_path（fr-attachment local.rs）已实现未暴露，本条款补 wire 暴露义务

## Open Questions

None.
