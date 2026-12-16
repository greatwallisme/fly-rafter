# fr-config 配置手册（`fr.patch.yml` / `.env`）

本文件面向使用者：讲清楚装配文件写在哪、补丁行怎么合并、环境变量从哪来，以及
PTC 模式与模型供应商切换的成品配方。需求真源是 `doc/prd.md` 第 6 节；实现事实以
`src/stack.rs`（分层装载）、`src/patch.rs`（补丁合并）、`src/env.rs`（`.env` 分层）
为准，两者冲突时以代码为准并提 issue。

---

## 1. 文件布局与优先级

装配 = 有序补丁层自底向上合并，后者覆盖前者：

| 顺序 | 层 | 位置 | 必需性 |
| ---- | ---- | ---- | ---- |
| 1 | 入口默认 bundle | 编译进二进制（`src/bundles/<entry>/fr.patch.yml`） | 恒在 |
| 2 | profile 的 bundle 栈 | `<FR_HOME>/profiles/<name>/profile.yml` 的 `bundles:` 列表 | 可选 |
| 3 | profile 补丁 | `<FR_HOME>/profiles/<name>/fr.patch.yml` | 可选（缺文件=空层） |
| 4 | 家目录补丁 | `<FR_HOME>/fr.patch.yml` | 可选（缺文件=空层） |
| 5 | 命令行覆盖 | `fr --patch <path> ...`（可多次） | 必需文件，缺文件即启动失败 |

- `FR_HOME` 解析顺序：显式 `FR_HOME` → `~/.fly-rafter`。
- 入口名即 profile 名：`headless` / `tui` / `acp` / `sdk`。首次使用某入口名会自动
  创建 `profile.yml`（`bundles: []`）与空白 `fr.patch.yml`，**绝不覆盖已有文件**。
- `<profile>/fr.yml` 是根文件，每次装载都会重写为空 `[]`。**请只编辑
  `fr.patch.yml`**；根文件只是给 boot 与 dump 提供同一个可读锚点。
- 入口默认 bundle 已含本文件提到的全部行（`llm-primary`、`llm-openai`、
  `llm-anthropic`、`tools`、`ptc` …）；新增行才需要 `insert`。

---

## 2. `fr.patch.yml` 语法

顶层必须是一个 **YAML 数组**，每个元素是一行补丁：

```yaml
- id: llm-primary          # 行身份（必需，insert 行除外）
  name: fr-llm-deepseek    # 插件名；覆盖行里只是匹配器
  config:                  # 整块替换，不做深合并
    model: deepseek-v4-pro
  disabled: false          # 可选；只写 disabled 的覆盖行仅翻转开关

- insert:                  # 新增行（append 到装配根）
    - id: my-extra
      name: fr-tools-builtin
      config: {}
```

合并规则（`src/patch.rs::compose`）：

1. `id` 是匹配键，必须命中已有行；`name` 是匹配器 —— 与目标行插件名不一致时
   **警告并跳过**，不致命。
2. 除 `id`/`name` 外的键**逐键覆盖**；`config` 是整键替换。想让某行同时保留旧键
   与新键时，必须把旧键一起重写。
3. `insert` 组把行追加到装配根；后续层仍可覆盖被插入的行。
4. 未命中 `id`、缺 `id`、`name` 不匹配都只产生警告；**任何解析错误 fail-closed**，
   启动终止。
5. 值支持 `!!js "<表达式>"`（受限表达式子集，可读 `env.*`），例如默认 bundle 里的：

   ```yaml
   policy: !!js "(env.FR_PERMISSION_MODE ?? 'workspace-write') === 'danger-full-access' ? 'never' : 'ask'"
   ```

---

## 3. `.env` 分层

启动时按两个目录加载 `.env`（`src/env.rs`）：

| 层 | 路径 | 作用域 |
| ---- | ---- | ---- |
| 项目层 | `<当前工作目录>/.env` | 当前目录启动的进程 |
| 家目录层 | `<FR_HOME>/.env` | 该 home 下所有启动 |

- 优先级：**已存在的进程环境 > 项目层 > 家目录层**（不会覆盖已设置的变量）。
- 两文件先整体解析校验，再统一应用；非 ENOENT 的读错误只警告并跳过该层。
- **bootstrap 专名不可写入 `.env`**（49 个精确名 + `FR_`/`XDG_`/`DYLD_`/`BASH_FUNC_`
  前缀）：包括 `PATH`、`HOME`、`FR_HOME`、`DEEPSEEK_BASE_URL`、`HTTP(S)_PROXY` 等。
  写了会直接终止启动，只能从父进程环境导出。**唯一例外**：四个代理名
  （`HTTP_PROXY`/`HTTPS_PROXY`/`ALL_PROXY`/`NO_PROXY`）允许写进 `<FR_HOME>/.env`
  （家目录层豁免——它不随仓库走；项目层 `.env` 写代理名同样拒启动，报错信息会
  提示改放家目录层）。
- 普通密钥（`DEEPSEEK_API_KEY`、`OPENAI_API_KEY`、`ANTHROPIC_API_KEY`）可以放
  `.env`。

```dotenv
# <FR_HOME>/.env
DEEPSEEK_API_KEY=sk-...
OPENAI_API_KEY=sk-...
ANTHROPIC_API_KEY=sk-ant-...
```

```bash
# 只能从启动环境传入（bootstrap-only）
export DEEPSEEK_BASE_URL=https://api.deepseek.com/anthropic
```

---

## 4. 常用配方

### 4.1 开启 PTC 模式（`run_code`）

`fr-tools` 行默认 `mode: native`。改成 `ptc` 后模型只看到 `run_code`，其余工具变成
程序内的 `tools.*` 绑定：

```yaml
- id: tools
  config:
    mode: ptc
    max-parallel-sub-calls: 10   # 子调用并发上限，1 = 串行
```

前置条件：

- `fr-ptc` 行必须在装配里（默认各入口 bundle 均已包含 `- id: ptc / name: fr-ptc`）；
  缺失时启动报 `mode "ptc" requires a PTC runtime`。
- `node` 在 PATH 上（默认 `launch.kind: node-script`、`launch.executable: node`），
  且版本提供 `module.stripTypeScriptTypes`（Node 22.13+ / 23.2+）。

可选运行时参数（`fr-ptc` 行）：

```yaml
- id: ptc
  config:
    execution-mode: per-call        # per-call（默认）| persistent-in-memory
    timeout-ms: 120000              # 单次程序预算，含嵌套工具与审批等待
    max-timeout-ms: 600000          # 可请求的上限
    max-output-bytes: 67108864      # 64MiB
    max-old-generation-size-mb: 512
    max-message-bytes: 134217728    # 128MiB
    max-pending-calls: 128
    grace-ms: 3000
    launch:
      kind: node-script             # persistent 模式必须 node-script
      executable: node
      # bootstrap-path: /abs/path/to/bootstrap.js
```

切换沙箱策略会中止在跑程序；`persistent-in-memory` 下还会清空保留变量。
程序需要更宽权限时由模型在 `run_code` 参数里带
`sandbox_permissions` + `justification`，审批只对本次执行生效。

### 4.2 DeepSeek：只换模型

模型选择只看行 id `llm-primary` 的 `provider` / `model` / `reasoning-effort`
（没有 `--model` 命令行开关）。内置目录只有 `deepseek-flash`、`deepseek-v4-pro`：

```yaml
- id: llm-primary
  config:
    model: deepseek-v4-pro
    reasoning-effort: high      # off | low | high | max，可省
```

DeepSeek 适配器的端点与密钥走环境变量：`DEEPSEEK_BASE_URL`（bootstrap-only）、
`DEEPSEEK_API_KEY`（可放 `.env`）。

### 4.3 OpenAI 或任意 OpenAI 兼容网关

`providers` 的**键名就是路由名**，`llm-primary.provider` 必须与之逐字一致；模型必须
在该路由的 `models` 里声明（无内置 catalog）。`api` 只支持 `openai-completions` /
`openai-responses`。

```yaml
- id: llm-primary
  config:
    provider: openai
    model: gpt-5.4
    reasoning-effort: high       # 可选

- id: llm-openai
  config:
    providers:
      openai:
        api: openai-completions
        base-url: https://api.openai.com/v1
        api-key-env: OPENAI_API_KEY
        models:
          - id: gpt-5.4
            context-window: 400000        # 默认 262144
            max-tokens: 128000            # 默认 32768
            input: [text, image]          # 默认 [text]
            # reasoning-efforts 是 level→wire 拼写的映射，或 false 关闭推理：
            reasoning-efforts: {low: low, high: high}
        # reasoning: high                 # 该路由的默认推理档（off|minimal|low|medium|high|xhigh|max）
```

第三方网关（one-api / vLLM / Ollama 等）只需换路由名、`base-url` 与模型 id：

```yaml
- id: llm-primary
  config:
    provider: my-gateway
    model: qwen3-max

- id: llm-openai
  config:
    providers:
      my-gateway:
        api: openai-completions
        base-url: https://gateway.example/v1
        api-key-env: MY_GATEWAY_KEY
        models:
          - id: qwen3-max
        # 可选：headers / session-id-header / compat / retry-policy / timeout-ms /
        #       stream-idle-timeout-ms / default-context-window /
        #       default-max-tokens / default-input
```

`api-key-env` 填的是**环境变量名**；密钥在首次请求时解析，缺失即 fail-closed 报错。

### 4.4 Anthropic

```yaml
- id: llm-primary
  config:
    provider: anthropic
    model: claude-sonnet-4-5

- id: llm-anthropic
  config:
    providers:
      anthropic:
        api: anthropic-messages          # 唯一支持值
        base-url: https://api.anthropic.com
        api-key-env: ANTHROPIC_API_KEY
        models:
          - id: claude-sonnet-4-5
            context-window: 200000
            max-tokens: 8192
```

```bash
export ANTHROPIC_API_KEY=sk-ant-...   # 也可写进 <FR_HOME>/.env
```

### 4.5 按 profile 隔离供应商

把配方写进对应 profile 的补丁即可，互不影响：

```text
<FR_HOME>/profiles/headless/fr.patch.yml   → DeepSeek
<FR_HOME>/profiles/tui/fr.patch.yml        → OpenAI
```

```bash
fr --profile tui
fr --profile headless "任务"
```

---

## 5. 校验与排错

```bash
fr dump-config --profile headless                  # 合并后的最终装配
fr dump-config --profile headless --default-only   # 只看入口默认 bundle
fr dump-config-schema --profile headless           # 各行键的 schema/默认值
fr dump-config --profile headless --patch ./x.yml  # 先验证临时补丁再启动
```

常见问题：

| 现象 | 原因 |
| ---- | ---- |
| `mode "ptc" requires a PTC runtime` | `fr-ptc` 行缺失或被 `disabled` |
| `unknown provider route` / 路由找不到 | `llm-primary.provider` 与 `providers` 键名不一致 |
| 启动即报模型/路由解析失败 | 模型 id 未写进该路由的 `models` 列表（openai/anthropic 无内置目录） |
| 模型回落到 `deepseek-flash` | 覆盖 `config` 时漏写 `model`（整块替换语义） |
| 首次请求报 missing credential | `api-key-env` 指向的变量未设置（fail-closed，非启动期报错） |
| `.env` 导致启动终止 | 写了 bootstrap 专名（如 `DEEPSEEK_BASE_URL`），只能 `export` |
| 补丁静默不生效 | `id` 未命中或 `name` 不匹配 —— 看 stderr 警告 |
