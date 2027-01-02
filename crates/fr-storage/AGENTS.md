# fr-storage（crates/fr-storage/）

storage-domain seam：声明式 domain 描述、每 domain 一条 FIFO 写链、JSON unit 后端（single 单文档 / per-record 逐记录；dsh storage/storage-domain/storage-json 一 crate）。

## 形态与契约

- 形态：cdylib 插件（ABI v11）。
- provide：`storage-domain`。
- inject：无。
- listen：无。

## 关键文件

- `src/facility.rs` — domain facility：按声明打开、单开强制、teardown 关闭残留。
- `src/domain.rs` — 权威内存态 + 每 domain 单条 FIFO 写链 + 变更 emit。
- `src/unit.rs` — 打开的单 unit：`single` 单文档 / `per-record` 目录逐记录。
- `src/atomic.rs` — 同目录临时文件 → fsync → rename 覆盖 → 父目录 fsync。
- `src/format.rs` — 磁盘 JSON 永远是当前净态：pretty 打印、稳定插入键序。
- `src/service.rs` — JSON-in/JSON-out 方法面。
- `src/error.rs` — StorageError + DomainError 合一错误词汇。
- `src/plugin_shell.rs` — dylib 壳：descriptor、烘焙存储根、emit 接线、导出表。

## 数据流与状态机

- 读取：同步从内存返回。
- 写入：入队到该 domain 的 FIFO 链 → 逐个原子发布 → emit 变更。`KvTable::delete_many`（`DeleteMany` 槽）在一槽内过滤存在键/去重、单次 unit `delete_records` 批量写，内存提交后逐键发 `Deleted` 事件；single 布局一次原子发布并失败回滚全部被删条目，per-record 布局先校验全部 key 再暂存改名并清理（暂存失败回滚）。
- 打开：facility 校验 domain 名 → 打开 unit → 交消费者校验记录。
- 记录 schema 归消费方包所有；消费方在 `load_all` 后校验，首条非法记录即拒绝 open。

## 失败路径与不变量

- 每 domain 单开：重复 open 必须拒绝；`CLOSE` 后 `Domain::close` 的 on_close 从 facility 移除域名，同进程可重开（teardown 的 close_all 兜底）。
- 写路径必须原子（temp → fsync → rename → fsync 父目录）；禁止非原子覆盖。
- 记录校验不在本 crate：facility 不替消费方解释 schema。
- 文件内容保持人类可读（pretty、稳定键序）是后端存在的理由。
- FIFO 链保证同域写的可见顺序；跨域不保证。

## 测试与合约

- `cargo test -p fr-storage`。
- e2e：`cargo test -p fr --test projections_serial_streak`（ACP 委托连续 6 次，覆盖投影缓存串行稳定；storage 域直接单测在 fr-storage）。
- 主合约：`task-req-fr-session-v4.spec.md`（REQ-FR-SESSION，投影缓存存储面）。
