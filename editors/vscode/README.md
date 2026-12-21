# Fly Rafter IDE — VSCode 扩展

把 VSCode 的当前文件路径与选中代码推送给 `fr` CLI，让 TUI 输入栏显示选区 pill、输出区显示摘要行，并在提交提示词时注入 `<ide-context>`。

- 打开/切换文件 → `fr` 知道当前文件路径
- 选中几行 → `fr` 知道文件路径 + 行范围 + 选中文本
- 与 `fr` 之间是 loopback WebSocket + 锁文件发现，仅 `127.0.0.1`

## 锁文件与协议

- 锁目录：`<FR_HOME>/ide/`（未设 `FR_HOME` 时为 `~/.fly-rafter/ide/`）
- 锁文件：`<port>.lock`，JSON 含 `pid` / `workspaceFolders` / `ideName` / `transport` / `authToken`
- 认证头：`x-fr-ide-authorization: <authToken>`
- 推送：`selection_changed`（JSON-RPC 2.0 notification，camelCase）
- 每次激活生成新 token + 随机端口，锁文件在扩展 dispose 时删除

## 编译与安装

```bash
cd editors/vscode
npm install
npm run compile
# 本地开发加载：
code --extensionDevelopmentPath="$PWD"
```

可选用 `npx @vscode/vsce package` 打出 VSIX，再 `code --install-extension fr-ide-0.1.0.vsix`。

扩展只是被动推送服务端；工作区归属判定在 `fr-ide` 插件侧完成：

- 会话工作域 = 当前 `working-directory` 的 cwd
- 锁文件的 `workspaceFolders` 用于连接预筛
- 读取时按选区 `filePath` 判断是否落在当前会话工作区内，其他项目的窗口不会进入本会话的 pill / 摘要 / 模型上下文
