# fr web 启动运维规程

`fr --profile web` 打印的 URL 打不开，绝大多数是**环境可达性**或**残留进程**，不是服务端缺陷。
本文件给出两类真实成因的判定与处置，以及本机自检命令。

服务启动逻辑的真源是 `crates/fr-web`；本文件只覆盖「服务已按设计启动，但浏览器到不了」的运维面。

## 1. 启动与参数

命令始终是 `fr --profile web`（品牌日志行 `fr web: <url>` 不是子命令）。常用旗标：

- `--host <ip>`：绑一个具体本地 IPv4/IPv6 字面量（**永不通配**，`0.0.0.0` 在 CLI 与 httpd schema 两层拒绝）。缺省 `127.0.0.1`。
- `--port <port>`：数字；`0` 让 OS 分配一个空闲端口。
- `--no-open`：不开默认浏览器。
- `--public-url <url>`：只改**广告**根（打印/打开/`FR_WEB_URL`），不给信任；浏览器可见 authority 需同时 `--trusted-host`。
- `--tls-cert <file>` + `--tls-key <file>`：成对，启用 HTTPS。
- `--dist <dir>`：服务已构建前端目录；缺省依次回退 `FR_WEB_DIST`、启动目录下 `web/dist`。

`fr --profile web --help` 只打印旗标面并退出 0，不绑端口。

## 2. 成因一：残留实例占端口（bind 失败）

**症状**：新进程 `exit 1`，stderr 出现

```
webserver: cannot bind 127.0.0.1:3080: Address already in use (os error 98); if another fr web is already serving this address, stop it (for example: pkill -f 'fr --profile web') or choose a different --port
```

**判定**：还有一份 `fr --profile web` 在跑（上一次没退出干净）。`Address already in use` 后缀的处置句是 fr 新增提示（PRD 19.2 条 85）。

```bash
ss -ltnp 'sport = :3080'      # 看谁占着端口
pgrep -af 'fr (--profile )?web'
```

**处置**：

```bash
pkill -f 'fr (--profile )?web'   # 停掉残留实例（同时命中 `fr web` 简写）
# 然后重跑；或换端口：
fr --profile web --port 3081
```

`Ctrl-C` / `SIGTERM` 正常停服会释放端口。若端口被非 fr 进程占用，改用 `--port`。

## 3. 成因二：loopback URL 在远程会话下不可达

**症状**：fr 正常启动、打印了 `fr web: http://127.0.0.1:3080/?token=...`，但浏览器一直转圈/连不上。

**判定**：fr 默认绑 `127.0.0.1`，打印的 URL 是 **loopback**。在 SSH / VSCode Remote / 容器里，URL 里的 `127.0.0.1` 指**浏览器所在机器**，不是跑 fr 的服务器——不转发就打不开。

自检（在跑 fr 的那台机）：

```bash
ss -ltnp 'sport = :3080'               # 确认 LISTEN 地址
curl -sS -o /dev/null -w '%{http_code}\n' http://127.0.0.1:3080/   # 服务端本机应可达
```

fr 在 **SSH 启动 + print-url + loopback 绑定 + 未设 `--public-url`** 时会打印一行可达性提示：

```
fr web: this URL binds 127.0.0.1, which a browser on another machine cannot reach; forward the port (for example: ssh -L 3080:127.0.0.1:3080 <this-host>) or rebind with --host <address> to a reachable interface
```

提示里的主机名是 URL 形（IPv6 loopback 记作 `[::1]`），可直接粘贴；若已用 `--public-url` 广告了一个可达根，该提示不打印（打印根已是可广告地址）。

**处置（二选一）**：

1. **端口转发**（推荐，保持只绑 loopback 不对外暴露）：在客户端建立本地转发，再访问 `http://127.0.0.1:3080/`。

   ```bash
   ssh -L 3080:127.0.0.1:3080 <this-host>
   ```

   VSCode Remote 通常自动转发端口；在「端口」面板确认 3080 已转发即可。

2. **换绑可达地址**（浏览器能直连服务器的 LAN IP 时）：

   ```bash
   fr --profile web --host "$(hostname -i | awk '{print $1}')"
   ```

   访问 fr 打印的 LAN URL。注意：非 loopback 明文 HTTP 会触发暴露警告（`restrict this port to a trusted proxy or network`）——绑到 LAN 即把端口暴露到该网络，按需加 `--tls-cert/--tls-key` 或收窄网络。

VSCode 里登录 shell 常带 `SSH_CONNECTION`/`SSH_TTY`，fr 据此抑制自动开浏览器（手上没有 GUI）但仍打印 URL——这是**设计内行为**，不是故障。

## 4. 其它可达性检查

- **前端未构建 / dist 缺席**：非仓库根 cwd 启动且无 `--dist`/`FR_WEB_DIST` 时，fr 打印 `fr web: static UI disabled ...`，根页 404。处置：在仓库根启动，或 `--dist web/dist`，或先构建前端（`scripts/checks/check-web.sh`）。
- **HTTPS 自签**：浏览器按未信任证书拒；证书链必须被客户端信任，或显式 `--trusted-host`。
- **token 丢失**：直接访问 `/`（无 `?token=`）会答 401 `fr web authentication required; reopen the URL printed by fr web.`——必须用 fr 打印的完整 token URL（或已建立 cookie）。复制 URL 时勿截断 `?token=...`。

## 5. 一键自检

```bash
# 1. 端口状态
ss -ltnp 'sport = :3080'
# 2. 服务端本机可达性（应 303→200）
curl -sSL -o /dev/null -w '%{http_code}\n' "http://127.0.0.1:3080/"
# 3. 跨地址可达性（换成实际绑定的地址）
curl -sS -o /dev/null -w '%{http_code}\n' "http://<bind-host>:3080/"
```

本机可达而浏览器不可达 = 成因二（转发/换绑）；本机也不可达 = 看是否残留实例（成因一）或未真正启动。

## 6. 启用 terminal-panel（opt-in 侧栏 Agent 终端）

`fr-terminal-panel` 不随 shipped bundle 挂载（对齐 dsh 实验 terminal bundle 的 opt-in 语义）。它注册的侧栏后端默认 `backend-type: shell`，会与 `fr-shell` 行的内置 `terminal-backend: true` 后端同名冲突（重复注册 fail-closed）。启用时必须在同一部署 patch 里关闭内置后端行并插入插件行：

```yaml
- id: shell
  name: fr-shell
  config:
    terminal-backend: false

- insert:
    - id: terminal-panel
      name: fr-terminal-panel
      config:
        read-user-terminals: true
```

若忘记关闭内置后端，激活会失败并给出重复注册提示（`a PTY backend named "shell" is already registered; when enabling terminal-panel set the fr-shell row's terminal-backend to false ...`）。

## 参考

- 启动面真源：`crates/fr-web/`（`runtime_glue.rs`、`http/listener.rs`、`web_startup.rs`）。
- 部署形态：见 `doc/prd.md` 18.5 与 §19.2 相关决策记录（原详案附录 v3 已删除）。
- 两处启动提示为 fr 新增（dsh 无）：PRD 19.2 条 85。
