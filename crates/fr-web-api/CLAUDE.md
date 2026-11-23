# fr-web-api（crates/fr-web-api/）

Web RPC 适配器聚合：session/commands/goals/userQuestions/skills/fileReferences + exact routes（附录 v3 §8/§9.1 B 案第 4 行）。

## 形态与契约

- 形态：cdylib 插件（ABI v8）。
- provide：webApi（marker）。
- inject：connection、typertGateway + 各领域服务。
- listen：无（W0 骨架）。

## 关键文件

- `src/plugin_shell.rs` — dylib 壳：descriptor。

## 数据流与状态机

- W0 只交付装配面：descriptor 声明 + describe 应答；无跨插件监听。

## 失败路径与不变量

- 未知方法 fail-loud（STATUS_FAILED + JSON error 体）。
- 服务名常量 owner 侧以测试钉住（W0 阶段值即附录 v3 §9.1 行表）。
- descriptor 静态 inject 与附录行表逐字一致；W0 装配探点钉无环。

## 测试与合约

- 合约：REQ-FR-WEB（`specs/generated/task-req-fr-web-web-m5.spec.md` 条款归属；切片场景随 W1–W5 绑定）。
- 落地面：W1-d 落 exact routes（/api/file、session.export、uploadFileBinary、deliverables 五路由）；W2 落 session 19 方法与各方法面。
