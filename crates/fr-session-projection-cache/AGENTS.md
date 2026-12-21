# fr-session-projection-cache（crates/fr-session-projection-cache/）

durable 投影 checkpoint 缓存：每会话在 `session_projcache` storage domain 上一条记录，写后端节流、冷读 seeding、hydration 与 listing 提示。

## 形态与契约

- 形态：cdylib 插件（ABI v10）。
- provide：`session-projection-cache`。
- inject：`storage-domain`, `session-projections`, `session-persistence`。
- listen：`session/created`, `session/disposed`, `session/event-count`。

## 关键文件

- `src/core.rs` — 三个 seam 上的缓存核心：storage 记录面、projection checkpoint/hydrate/view 面、session header 读取面。
- `src/worker.rs` — 写后端 worker：强制边（created/turn-end/disposed）立即 flush，其余已提交事件按 count/interval 节流；失败只记录。
- `src/identity.rs` — checkpoint 绑定的日志身份（不可变 header 字段 + 精确继承切点）。
- `src/config.rs` — 两个节流参数均为部署显式配置，无通用默认值。
- `src/plugin_shell.rs` — dylib 壳与事件接线；服务名与方法选择子由本 crate 持有（消费方以本地常量 + 等值钉测绑定）。

## 数据流与状态机

- 事件到达 → worker 更新 dirty 记账 → 强制边（created/turn-end/disposed）立即写；其余事件累积到阈值/间隔再写。
- 冷读：checkpoint 命中 → 反序列化 → 身份与版本校验 → fold 单元经 endpoint 推进到 watermark；push 单元停留在存储 watermark。
- 身份/版本不匹配：丢弃记录，不做迁移。

## 失败路径与不变量

- 缓存永远是 fold 捷径，不是权威：写失败只增加下次冷读的尾部重放成本。
- 记录必须绑定精确日志身份；同一 session id 的不同生命周期不得复用记录。
- 两个节流参数必须显式配置（缺省即配置错误）。
- 单 worker 线程拥有 dirty 状态；不得从事件回调直接写。

## 测试与合约

- `cargo test -p fr-session-projection-cache`。
- e2e：`cargo test -p fr --test projections_serial_streak`。
- 主合约：`task-req-fr-session-v4.spec.md`（REQ-FR-SESSION，REQ-FR-SESSION-23）。
