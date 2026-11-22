# bug.md — 模型流失去流式：思考与正文在响应结束时整批落屏

| 项 | 内容 |
| --- | --- |
| 报告时间 | 2026-11-22 |
| 报告人 | 用户（TUI 实测） |
| 诊断 | 本文件（代码定位 + 两级实测探针） |
| 状态 | **根因已确定，修复未落地**（等待裁决是否按七步合约流开工） |
| 严重度 | P1：四个入口（TUI / headless / ACP / SDK）全部失去增量输出 |
| 影响面 | `fr-llm-deepseek`、`fr-llm-anthropic`、`fr-llm-openai` 三条 provider 路由全部中招 |

---

## 1. 一句话结论

不是模型、不是 TUI 渲染、不是 agent-loop 的帧批处理。断点在 **provider 适配器的 worker 线程：chunk 塞进 std mpsc 后从不唤醒消费者**——

`crates/fr-llm/src/generation.rs:887` 的 `drive_stream()` 在 `Poll::Pending` 后于 condvar 上无限期等待，唯一唤醒源是流注册的 `Waker`；而三条 provider 的 `spawn_generation()` 只在 **worker 结束**时调用一次 `wake()`。于是从第 2 个 chunk 起，全部 chunk 滞留在通道里，直到整个 HTTP 响应（思考 + 正文 + 结算）结束才被一次性 drain，再经 agent-loop 的帧批处理一次性送进 TUI，**一帧画完**。

---

## 2. 现象

- TUI：思考阶段界面只显示 `● running`，没有任何 `Reasoning` 正文；思考「生成完」的瞬间，整段思考 + 正文几乎同帧落下。
- 偶发「先蹦一个词然后卡住」：取决于 drive 线程首次 poll 与首个 `send` 的先后——若首 poll 发生在首个 `send` 之后，首 chunk 会被立刻取走（见 §5.1 实测的第一条时间戳 0.010s）。
- headless 默认模式（reasoning 流到 stderr）同样整批：8 个 thinking delta 在同一毫秒出现。
- 用户感知偏差来源：思考是长阶段（十几秒），正文很短；唤醒发生在**整个响应**结束时，所以主观上像「思考生成完才一股脑吐出来」，实际上正文也是同一批帧到的。

---

## 3. 链路与断点

### 3.1 正确工作的层（已逐段核对）

| 层 | 位置 | 行为 |
| --- | --- | --- |
| provider wire | `fr-llm-deepseek/src/adapter.rs:765`（`consume_response`）/ `:887` 与 `:923`（`dispatch_frame` 发送点） | SSE 逐帧解析，逐 delta 产出 `StreamChunk`（thinking_delta → `ReasoningDelta`） |
| fr-llm hub | `fr-llm/src/generation.rs:1176` `spawn` → `:887` `drive_stream` | 每次 `on_chunk` 写入 per-generation FIFO 并 `notify` |
| agent-loop | `fr-agent-loop/src/agent_events.rs:492` `emit_assistant_stream`、`:73` `STREAM_MIRROR_BATCH = 32`、`:507` | 帧在 32 帧满、attempt 边界或显式 flush 时上车；`driver.rs:2375` `pump_generation` 每次唤醒后 `:2397` flush |
| TUI 投影 | `fr-tui/src/model.rs:1093`（ReasoningDelta 累积）、`:1167`（`stream_reasoning`）、`ui.rs:509` `stream_lines` | 渲染期先画 reasoning live tail，再画正文；`show_reasoning` 只做渲染期门控 |

结论：这些层最坏引入 32 帧 / 33ms 帧预算的延迟，**不会**造成「整批落屏」。

### 3.2 断点

```rust
// crates/fr-llm/src/generation.rs:884-887
/// stream's registered waker fires (the three first-party streams are
/// channel-backed: their own senders wake on every chunk and on close).
fn drive_stream( ... ) {
    ...
    Poll::Pending => {
        let notified = lock_notified(&gate);
        if !*notified {
            let _woken = gate.ready.wait_while(notified, |flag| !*flag)  // 无限期
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }
}
```

上面这段文档注释是**错误的前提**：它声称三条 provider 的 sender「每个 chunk 都唤醒」。实际代码：

```rust
// crates/fr-llm-deepseek/src/adapter.rs:241  spawn_generation
let (sender, receiver) = channel::<StreamChunk>();
let signal: Arc<Mutex<Option<Waker>>> = Arc::new(Mutex::new(None));
let wake_signal = Arc::clone(&signal);
let worker_sender = sender.clone();
std::thread::spawn(move || {
    let outcome = run_stream(&dependencies, &options, &connection, &worker_sender); // ← 期间零唤醒
    if let Err(error) = outcome { let _ = worker_sender.send(fr_error_record(&error)); }
    drop(worker_sender);
    wake(&wake_signal);        // ← 只有这里唤醒一次
});
```

- `run_stream` 内部所有发送点（deepseek `adapter.rs:923`；anthropic `:876/:879/:1566/:1582`；openai `:865/:868/:1772/:1797`）都是裸 `Sender::send`，没有任何 `wake`。
- `ChannelStream::poll_next`（deepseek `:286`、anthropic `:709`、openai `:701`）在注册 waker 后 `try_recv`，队列空即 `Poll::Pending`。
- 于是：**第 2 个 chunk 起全部滞留**，直到 worker 结束的 `wake` 把 drive 线程叫醒，一次 drain 走完全部剩余 chunk。

---

## 4. 为什么既有测试没抓住

| 关口 | 为什么失效 |
| --- | --- |
| `fr-llm` 单测 | `generation.rs:2055` 的 `TestChannelStream` 配 `TestSender`（`:2085` 注释「contract ("their own senders wake on every chunk and on close")」）——**测试替身每个 chunk 都 `wake`，比生产实现更正确**，所以 `begin_drain_round_trips_in_order` 之类的用例永远覆盖不到这个缺口 |
| `tui_smoke` 的表格 holdback | `scripts/tui-smoke.sh` 在 `wait_for "Here is the table:"` 后紧跟 `expect_absent`（表格半行不可见）。该断言只在「首半段单独到达、文本仍以未闭合表格行结尾」时才有判别力：整批到达时表格已闭合、holdback 不触发，**按代码推演此步应当报红**。因此要么最近的四关回执里这一步并未真正生效（tmux 采样竞态 / 环境跳过），要么回执已过期——修复时必须现场复核并在探针里补一条真正的中间态断言（见 §6.2-3） |
| headless e2e | `headless_run.rs` 只断言 reasoning 文本**存在**（`stderr.contains("fr: reasoning:")`），从不断言到达时序 |
| 冒烟/验收回执 | 全部是「内容正确」类断言，没有任何一条断言「首个 delta 在 worker 结束前到达」 |

### 4.1 缺陷年龄与溯源

- `ChannelStream` + worker 线程 mpsc + 共享 waker 这套载体，自 `fr-llm-deepseek` 网络执行面切片落地时就存在（commit `93bf613`，`crates/fr-llm-deepseek/src/adapter.rs` 初次引入即为「只在 worker 结束 wake」）；**不是近期回归，而是从来没流过**。
- 该载体随后被 `fr-llm-anthropic`、`fr-llm-openai` 按同一形状复制，缺陷随之传播到三条路由。
- 唯一曾正确实现的版本在测试替身里：`fr-llm/src/generation.rs` 的 `TestSender`（每个 chunk 都 wake），所以单测层永远看不到差异。

---

## 5. 实测证据

探针脚本见 §9（可直接复跑）。测量环境：本机 debug 构建，`cargo build --workspace` 后。

### 5.1 单元探针：fr-llm hub 本身没有问题

形状：provider 同款 `ChannelStream`（waker 注册 → `try_recv` → Pending），worker 每 150ms 发 1 个 chunk，共 4 个，**只在 worker 结束时 wake**。观察 `GenerationService::drain` 的时间戳：

```
drain batches (seconds, chunk count): [(0.010166729, 1), (0.603755666, 3)]
```

解读：首个 chunk 立刻被取走（首 poll 晚于首 send），随后 drive 线程 park，剩余 3 个 chunk 直到 0.60s（worker 结束）才一次性出现。**hub 的 drain/notify 是好的，缺陷在唤醒。**

### 5.2 端到端探针（修复前）：真实二进制 + 慢速 mock provider

- mock Messages SSE：thinking 8 个 delta，每 0.5s 一个；正文 8 个 delta，每 0.5s 一个；服务端写完所有帧约 8.5s（探针时间戳里的 11.63s 含进程启动、标题请求等开销）。
- 被测：`target/debug/fr headless "probe streaming"`（headless 默认模式把 reasoning delta 实时写 stderr），按字节给 stderr/stdout 打时间戳。

```
token -> first sighting (seconds, stream):
  THINK-1    (11.63, 'stderr')
  THINK-2    (11.63, 'stderr')
  ...
  THINK-8    (11.63, 'stderr')
  ANSWER-1   (11.71, 'stdout')
  ...
  ANSWER-8   (11.71, 'stdout')
think spread: 11.63..11.63
answer spread: 11.71..11.71
```

解读：8 个思考 delta 在**同一时刻**（生成结束后的结算点）全部出现，没有一个随 0.5s 节奏到达。stdout 的整批属预期（headless 只把最终答案写 stdout），关键证据是 stderr 的 reasoning 流也是整批。

### 5.3 反证：给 provider 加唤醒心跳后立刻恢复流式

临时补丁（仅诊断，已撤销）：在 `fr-llm-deepseek::spawn_generation` 里起一个 10ms `wake(&signal)` 心跳线程，其余代码不动，`cargo build --workspace` 后复跑同一探针：

```
THINK-1 (1.16) THINK-2 (1.65) THINK-3 (2.16) THINK-4 (2.66)
THINK-5 (3.15) THINK-6 (3.66) THINK-7 (4.16) THINK-8 (4.66)
think spread: 1.16..4.66
```

与服务端 0.5s 节奏逐点吻合（0.5s 间隔 + ~0.15s 启动开销）。**根因在唤醒缺失这一点被闭环证实**。

> 补丁与探针文件均已撤销：`crates/fr-llm-deepseek/src/adapter.rs` 已 `git checkout` 还原，临时测试文件已删除，并已 `cargo build --workspace` 重建插件工件；重建后用同一探针复验，仍为 `think spread: 11.63..11.63`（缺陷在场），确认先前的心跳加速只存在于诊断窗口内。`git status`：仅新增本文件与一条本会话之前就存在的 `.planning/.active_plan` 改动。

---

## 6. 修复方案（建议）

### 6.1 首选：fr-llm 提供唯一一份 `chunk_channel()`，三 provider 复用

三条 provider 各自手抄了 `ChannelStream` + `wake`（三份同构代码），这正是「测试替身与生产实现不一致」的温床。把通道收敛到 `fr-llm::generation`：

```rust
pub struct ChunkSender {
    sender: Sender<StreamChunk>,
    signal: Arc<Mutex<Option<Waker>>>,
}

impl ChunkSender {
    pub fn send(&self, chunk: StreamChunk) -> Result<(), SendError<StreamChunk>> {
        let outcome = self.sender.send(chunk);
        self.wake();          // ← 每个 chunk 都唤醒
        outcome
    }
    fn wake(&self) {
        if let Ok(slot) = self.signal.lock()
            && let Some(waker) = slot.as_ref()
        {
            waker.wake_by_ref();   // 保留 waker：一次 send 失败不再依赖重新注册
        }
    }
}

impl Drop for ChunkSender {
    fn drop(&mut self) { self.wake(); }
}

pub fn chunk_channel() -> (ChunkSender, Pin<Box<dyn Stream<Item = StreamChunk> + Send>>) { ... }
```

要点：

- **在 `send` 之后 wake**（先入队后唤醒），与 `WakeGate` 的「poll 前重置 flag、Pending 后复查 flag」配合，竞态安全（`generation.rs:860` `WakeGate` 与 `:906-920` 的 Pending 复查逻辑已为此准备，`Poll::Pending` 分支会复查 `notified` 而不睡）。
- 用 `wake_by_ref`（或 clone 后 wake）而不是现在的 `take()`：`take()` 会让一次唤醒后再无 waker，突发多 chunk 时只能靠消费者重新注册。
- 三个 provider 删除各自的 `ChannelStream`/`wake`/`channel()` 组合，改调 `chunk_channel()`；`terminal_error_stream` 一并用它。
- 顺带把 `drive_stream` 文档注释里的错误前提（「their own senders wake on every chunk」）改成事实描述，或删除。

### 6.2 回归测试（必须能红）

1. **fr-llm 单测**：`hub_delivers_a_provider_shaped_stream_incrementally` —— provider 形状流（worker 每 100ms 发 1 个 chunk、共 5 个），断言「首个非空 drain 出现在 worker 结束前，且 done 之前至少有 3 次非空 drain」。用 `chunk_channel()` 真实现，禁止再手写 `TestSender`。
2. **e2e**：`crates/fr/tests/headless_run.rs` 增加慢速 SSE 场景 —— mock server 写首个 thinking delta 后 `sleep(3s)` 再写余下内容；测试在 1.5s 内必须从 stderr 读到首个 reasoning 文本，否则失败（窗口足够宽，避免负载 flake）。
3. **smoke 加固**：`scripts/tui-smoke.sh` 的 holdback 步骤补一条显式的**中间态**断言——先确认首半段可见、表格不可见，再等整句到达后表格可见；现有断言依赖采样时机，判别力不足（见 §4）。

### 6.3 待复查的同型点

- `fr-llm/src/plugin_shell/channel.rs`（dylib 代理侧 FIFO：`signal.notify_all()` 的调用点是否覆盖「每次入队」而非只在 drain 结算时）。
- `fr-tui/src/bus.rs` 的 `Notify` 与 `BusEvent::Frames` 合并：合并只在同类相邻帧，不会丢数据；修复后需确认 256 容量 + 33ms 帧预算在高 token 速率下不触发 `Lagged` 全量 resync。

---

## 7. 验收标准

1. §9 探针复跑：thinking delta 的首次出现时间与服务端节奏同阶（相邻 delta 间隔 ≈ 服务端间隔），**不得**出现「全部同一时间戳」。
2. `fr-tui` 实机：`Reasoning` 正文随思考推进逐段出现，不再在结算帧整段闪现（需 pty/tmux 环境；本沙箱内 tmux/pty 被禁，探针以 headless stderr 作为等价观测面）。
3. 新增回归测试能对未修复代码报红、对修复代码报绿。
4. `cargo build --workspace` 前置 + 四关（fmt/clippy/test/doc）全绿，回执写入提交说明；`FR_DSH_SOURCE` 在位。

---

## 8. 未决 / 风险

- 修复触及 `fr-llm` 公共面（新增 `chunk_channel`）与三个 provider crate，按 CLAUDE.md 属实现任务，须走七步合约流（合同场景先行：provider 流必须增量交付）。
- `fr-llm-anthropic` / `fr-llm-openai` 的缺陷是**读码确认**（与 deepseek 同构、同一 `ChannelStream` + 末尾唤醒），未像 deepseek 那样做二进制级反证；修复后应用同一探针分别跑一遍两条路由。
- 唤醒频率：每 chunk 一次 `notify_all` + condvar 唤醒，token 级（数十/秒）成本可忽略；若后续接超高吞吐路由，可改为 `send` 后置位 + 批量唤醒，但**不得**退回「只在结束时唤醒」。

---

## 9. 附录：可复跑的探针

### 9.1 mock Messages SSE（`server.py`）

```python
#!/usr/bin/env python3
import argparse, json, sys, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

THINK = [f"THINK-{i} " for i in range(1, 9)]
TEXT = [f"ANSWER-{i} " for i in range(1, 9)]

def frame(kind, data):
    return f"event: {kind}\ndata: {json.dumps(data)}\n\n"

def exchange():
    yield frame("message_start", {"type": "message_start", "message": {"usage": {"input_tokens": 5, "output_tokens": 1}}})
    yield frame("content_block_start", {"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": ""}})
    for token in THINK:
        yield frame("content_block_delta", {"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": token}})
    yield frame("content_block_stop", {"type": "content_block_stop", "index": 0})
    yield frame("content_block_start", {"type": "content_block_start", "index": 1, "content_block": {"type": "text", "text": ""}})
    for token in TEXT:
        yield frame("content_block_delta", {"type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": token}})
    yield frame("content_block_stop", {"type": "content_block_stop", "index": 1})
    yield frame("message_delta", {"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 9}})
    yield frame("message_stop", {"type": "message_stop"})

class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.0"
    def log_message(self, fmt, *args):  # noqa: A002
        pass
    def do_POST(self):  # noqa: N802
        length = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(length).decode("utf-8", "replace")
        if "Create a concise title for an AI coding-assistant session" in body:
            self.send_response(500); self.send_header("Content-Length", "0"); self.end_headers(); return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Connection", "close")
        self.end_headers()
        for part in exchange():
            self.wfile.write(part.encode()); self.wfile.flush(); time.sleep(0.5)

def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--port-file", required=True)
    args = parser.parse_args()
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    with open(args.port_file, "w", encoding="utf-8") as handle:
        handle.write(str(server.server_address[1]))
    server.serve_forever()

if __name__ == "__main__":
    main()
```

> 注：标题请求（`Create a concise title ...`）必须返回 500，否则会把 scripted 应答吃掉一个。

### 9.2 时间戳探针（`probe.py`）

```python
#!/usr/bin/env python3
"""Timestamp the first appearance of each scripted token in `fr headless`."""
import os, re, subprocess, threading, time

ROOT = "/home/greatwallisme/project/fly-rafter"   # repo 根
WORK = "/tmp/fr-stream-probe/work"                # 隔离的 FR_HOME / cwd
PORT = open(f"{WORK}/port").read().strip()

def main():
    os.makedirs(f"{WORK}/ws", exist_ok=True); os.makedirs(f"{WORK}/home", exist_ok=True)
    env = dict(os.environ, FR_HOME=f"{WORK}/home", DEEPSEEK_API_KEY="probe",
               DEEPSEEK_BASE_URL=f"http://127.0.0.1:{PORT}")
    started = time.monotonic()
    proc = subprocess.Popen([f"{ROOT}/target/debug/fr", "headless", "probe streaming"],
                            cwd=f"{WORK}/ws", env=env,
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    seen, pattern = {}, re.compile(rb"(THINK-\d|ANSWER-\d)")

    def watch(stream, name):
        buffer = b""
        while chunk := stream.read(1):
            buffer = (buffer + chunk)[-16:]
            now = round(time.monotonic() - started, 2)
            for match in pattern.finditer(buffer):
                seen.setdefault(match.group(0).decode(), (now, name))

    threads = [threading.Thread(target=watch, args=(proc.stderr, "stderr")),
               threading.Thread(target=watch, args=(proc.stdout, "stdout"))]
    for thread in threads: thread.start()
    proc.wait(timeout=60)
    for thread in threads: thread.join(timeout=5)
    for token in [f"THINK-{i}" for i in range(1, 9)] + [f"ANSWER-{i}" for i in range(1, 9)]:
        print(f"  {token:10s} {seen.get(token)}")

if __name__ == "__main__":
    main()
```

运行：

```bash
cargo build --workspace
mkdir -p /tmp/fr-stream-probe/work/ws /tmp/fr-stream-probe/work/home
python3 server.py --port-file /tmp/fr-stream-probe/work/port &
# 等 port 文件出现后
python3 probe.py
```

判读：THINK-1..8 的时间戳若全部相同（且接近进程结束时刻）→ 缺陷在场；若按 ≈0.5s 递增 → 修复生效。

### 9.3 单元探针（可作为回归测试雏形）

```rust
// 形状 = 三条 provider 的 ChannelStream：注册 waker → try_recv → Pending；
// worker 每 150ms 发 1 chunk，共 4 个；修复前只在末尾 wake。
let source = Arc::new(ProbeSource);
let service = GenerationService::new(quiet_notify());
service.register_source("probe", source);
let id = service.begin(request, None).expect("begin");
loop {
    std::thread::sleep(Duration::from_millis(10));
    let batch = service.drain(&id).expect("drain");
    if !batch.chunks.is_empty() {
        stamps.push((started.elapsed().as_secs_f64(), batch.chunks.len()));
    }
    if batch.done { break; }
}
// 断言：首个非空 drain < 0.30s（worker 仍在跑）；修复前实测 [(0.010,1),(0.604,3)]
```
