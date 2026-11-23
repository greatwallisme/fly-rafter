# fr-web-gateway（crates/fr-web-gateway/）

Web 网关：remote.mux / schema gate / $events（附录 v3 §6/§9.1 B 案第 3 行）。

## 形态与契约

- 形态：cdylib 插件（ABI v8）。
- provide：typertGateway。
- inject：webServer、connection、remoteAccess。
- listen：无（W0 骨架）。

## 关键文件

- `src/plugin_shell.rs` — dylib 壳：descriptor（静态 inject 三面）。

## 数据流与状态机

- W0 只交付装配面：descriptor 声明 + describe 应答；无跨插件监听。

## 失败路径与不变量

- 未知方法 fail-loud（STATUS_FAILED + JSON error 体）。
- 服务名常量 owner 侧以测试钉住（W0 阶段值即附录 v3 §9.1 行表）。
- descriptor 静态 inject 与附录行表逐字一致；W0 装配探点钉无环。

## 测试与合约

- 合约：REQ-FR-WEB（`specs/generated/task-req-fr-web-web-m5.spec.md` 条款归属；切片场景随 W1–W5 绑定）。
- 落地面：W1-c 落四上行/三下行帧协议、1003/1008、262144 上行预算、心跳 2000ms×2、exact named args 与 access 时序。
