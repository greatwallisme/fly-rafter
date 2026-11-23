# fr-web（crates/fr-web/）

Web 入口载体：httpd + static + runtime（附录 v3 §3/§5/§9.1 B 案第 1 行）。

## 形态与契约

- 形态：cdylib 插件（ABI v8）。
- provide：web-startup、webServer、webApp。
- inject：无（connection 经激活期惰性 ctx.inject 消费；W0 装配探点钉无静态环）。
- listen：无（W0 骨架）。

## 关键文件

- `src/plugin_shell.rs` — dylib 壳：descriptor（三 provide、零静态 inject）、web-startup 的 ADOPT_FACTS 事实中转（Mutex 快照，headless 先例）、describe。

## 数据流与状态机

- W0 只交付装配面：descriptor 声明 + describe 应答；无跨插件监听。

## 失败路径与不变量

- 未知方法 fail-loud（STATUS_FAILED + JSON error 体）。
- 服务名常量 owner 侧以测试钉住（W0 阶段值即附录 v3 §9.1 行表）。
- descriptor 静态 inject 与附录行表逐字一致；W0 装配探点钉无环。

## 测试与合约

- 合约：REQ-FR-WEB（`specs/generated/task-req-fr-web-web-m5.spec.md` 条款归属；切片场景随 W1–W5 绑定）。
- 落地面：W0 骨架只交付装配面；W1-a 落 httparse/chunked_transfer/tungstenite/rustls/flate2 载体栈、路由双表、index 注入表、bind/TLS/gzip 校验与协议硬化族。
