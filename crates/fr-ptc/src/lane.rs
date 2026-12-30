// Rust guideline compliant 2026-11-08
//! The per-run sub-dispatch driver lane (dsh `ptc.ts:417-667`).
//!
//! One ordered lane per program run: every ordered stage (the
//! dispatch-start append, the prepare gate, the commit/finalize pass,
//! the context deferral, the settle append) runs on the single driver
//! thread, and only the around-dispatch body stage overlaps, up to the
//! overlap cap, with an exclusive call holding its barrier through its
//! commit.
//!
//! The synchronous-per-call stage model (`fr-tools` registry doc) maps
//! the dsh async waterfall onto: the driver thread owns the ordered
//! passes; each started body runs on its own lane thread through the
//! wire `dispatch-wait` face (the per-run private scheduler — the
//! shared settle queue and its agent-keyed drain stay the native
//! loop's exclusive channel).

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, mpsc};

use serde_json::{Value, json};

/// The scheduling mode one classification resolves to (the fr-tools
/// wire vocabulary).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// May overlap with siblings up to the cap.
    Parallel,
    /// Runs alone and holds the barrier through its commit.
    Exclusive,
}

/// The minted preparation (the `WirePreparation` wire shape).
#[expect(
    clippy::derive_partial_eq_without_eq,
    reason = "the exec/result serde_json::Value fields embed f64, so Eq is not derivable"
)]
#[derive(Debug, Clone, PartialEq)]
pub enum Prepared {
    /// Run the around-dispatch and body stages.
    Dispatch {
        /// The minted execution's wire identity (carries the token).
        exec: Value,
    },
    /// Skip dispatch; the result still receives post-execute.
    PostResult {
        /// The minted execution's wire identity.
        exec: Value,
        /// The pre-dispatch outcome.
        result: Value,
    },
    /// Skip post-execute; the result already matches failure semantics.
    FinalResult {
        /// The minted execution's wire identity.
        exec: Value,
        /// The terminal outcome.
        result: Value,
    },
}

/// One settled body (the `WireSettle` wire shape).
#[expect(
    clippy::derive_partial_eq_without_eq,
    reason = "the result serde_json::Value field embeds f64, so Eq is not derivable"
)]
#[derive(Debug, Clone, PartialEq)]
pub struct Settle {
    /// Whether the result still receives post-execute.
    pub needs_post: bool,
    /// The settled tool result (`ToolExecutionResult` wire JSON).
    pub result: Value,
}

/// The ordered scheduler face the lane drives (the dsh
/// `TOOL_RUNTIME_SCHEDULER` plus the registry-private invokers; seam
/// for unit tests, production wires the fr-tools service methods).
pub trait LaneScheduler: Send + Sync {
    /// Stage 1: mint the execution and run the pre-dispatch gate.
    ///
    /// # Errors
    ///
    /// The wire refusal (transport or decode class).
    fn prepare(&self, call: &Value) -> Result<Prepared, String>;
    /// The body stage, run synchronously to its settle (the wire
    /// `dispatch-wait` method; the per-run private scheduler).
    ///
    /// # Errors
    ///
    /// The wire refusal; the lane converts it into a synthetic error
    /// settlement so the ordered commit cursor never parks.
    fn dispatch_wait(&self, token: u64) -> Result<Settle, String>;
    /// Stage 4 for a post-result settle.
    ///
    /// # Errors
    ///
    /// The wire refusal.
    fn finalize(&self, token: u64, result: &Value) -> Result<Value, String>;
    /// Stage 4 for a final-result settle.
    ///
    /// # Errors
    ///
    /// The wire refusal.
    fn finish(&self, token: u64, result: &Value) -> Result<Value, String>;
    /// The lazy per-start reclassification (dsh `executionMode(input)`
    /// over the model step whose declarations admit the call).
    fn execution_mode(
        &self,
        agent: Option<&str>,
        name: &str,
        arguments: &Value,
        tool_step: Option<u64>,
    ) -> Mode;
    /// Aborts one in-flight sub-execution (the wire `cancel` method).
    fn cancel(&self, token: u64);
}

/// The lane's side-effect face (seam for unit tests).
///
/// The durable log appends, the dispatch-log reshape (contained on
/// this side too: a transport failure falls back to the settled
/// content verbatim), and the outer-execution context deferral.
pub trait LaneEffects: Send + Sync {
    /// Appends one durable session event (log-only record).
    fn append_event(&self, event_type: &str, data: Value);
    /// Runs the `tools/ptc-dispatch-log` chain over one settled
    /// sub-dispatch.
    ///
    /// # Errors
    ///
    /// The contained transport failure: the caller falls back to the
    /// settled content verbatim (the dsh `shapeDispatchLog`
    /// containment, this side of the wire).
    fn shape_dispatch_log(&self, dispatch: &Value) -> Result<Vec<Value>, String>;
    /// Defers contexts and a turn conclusion onto the outer execution
    /// (the wire `defer-contexts` method).
    fn defer_contexts(&self, contexts: Vec<Value>, concludes_turn: bool);
}

/// One queued or committed dispatch (dsh `PendingDispatch`).
struct Dispatch {
    // (the wire-id key lives in the pending map)
    /// The opaque sub-call id (`<parent>:ptc:<n>`).
    sub_call_id: String,
    /// The dispatched sub-tool name.
    name: String,
    /// The binding-time schema snapshot.
    schema: Option<Value>,
    /// The sibling-parsed arguments for the durable log.
    arguments_logged: Value,
    /// The detached arguments for the dispatch.
    arguments_dispatched: Value,
    /// The program's settle channel sender.
    settle_tx: Mutex<Option<mpsc::Sender<Result<crate::runtime::BindingValue, String>>>>,
    // (the wire-id key lives in the pending map)
    /// The parked body outcome: (`needs_post`, `exec`, `result`).
    parked: Mutex<Option<(bool, Value, Value)>>,
    /// Whether the body stage settled (the commit cursor's gate).
    settled: AtomicBool,
    /// The classification this entry started under.
    mode: Mutex<Option<Mode>>,
}

impl Dispatch {
    /// Resolves the program's outcome: the canonical value on success,
    /// the dsh error message on failure (the worker wraps it in
    /// `ToolCallError` keyed by the tool name).
    fn outcome(result: &Value) -> Result<crate::runtime::BindingValue, String> {
        if result.get("kind").and_then(Value::as_str) == Some("success") {
            Ok(crate::runtime::BindingValue {
                value: result.get("value").cloned().unwrap_or(Value::Null),
                inspection: None,
                content: Some(
                    result
                        .get("content")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default(),
                ),
            })
        } else {
            let message = result
                .get("error")
                .and_then(|error| error.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("tool call failed");
            Err(message.to_owned())
        }
    }
}

/// The driver-thread lane state.
struct LaneState {
    /// The submission queue, keyed by the wire call id (the frame
    /// arrival order the runtime serializes; starts pop the smallest
    /// id, the dsh submission order).
    pending: BTreeMap<u64, Arc<Dispatch>>,
    /// The commit queue in submission order (the cursor's line).
    commit: VecDeque<Arc<Dispatch>>,
    /// The started, not-yet-settled body count.
    in_flight: usize,
    /// Whether an exclusive call holds the barrier.
    exclusive_active: bool,
    /// The run-over reason, once the run settled.
    aborted: Option<String>,
    /// The next wire call id that may start (the dense-id
    /// watermark; smaller ids not yet submitted hold the line).
    expected: u64,
    /// The started-but-unsettled execution tokens (abort arm).
    live_tokens: Vec<u64>,
    /// The settle-append side work (drained at run settlement).
    log_work: VecDeque<std::thread::JoinHandle<()>>,
    /// The driver thread's join handle (taken by `finish`).
    driver: Option<std::thread::JoinHandle<()>>,
}

impl Default for LaneState {
    fn default() -> Self {
        Self {
            pending: BTreeMap::new(),
            commit: VecDeque::new(),
            in_flight: 0,
            exclusive_active: false,
            aborted: None,
            // The runtime mints wire call ids densely from 1 (the
            // strict-increment protocol check), so the lane starts the
            // contiguous prefix and never starts a later call before
            // its predecessor submitted — the dsh submission order,
            // where binding invocation itself is single-threaded.
            expected: 1,
            live_tokens: Vec::new(),
            log_work: VecDeque::new(),
            driver: None,
        }
    }
}

/// The outer execution facts every sub-call and log record carries
/// (the dsh `exec` bundle reduced to the wire-carriable face).
#[derive(Debug, Clone)]
pub struct OuterFacts {
    /// The outer execution token (the `parent` marker and defer key).
    pub token: u64,
    /// The root model-requested call id.
    pub root_call_id: String,
    /// The outer model step whose declarations admit nested calls.
    pub tool_step: Option<u64>,
    /// The outer `run_code` call id.
    pub call_id: String,
    /// The calling agent (the session identity), when bound.
    pub agent: Option<String>,
}

/// The per-run driver lane (dsh `createRunCodeTool`'s scheduler
/// closure group, reified).
pub struct DriverLane {
    state: Mutex<LaneState>,
    condvar: Condvar,
    scheduler: Arc<dyn LaneScheduler>,
    effects: Arc<dyn LaneEffects>,
    max_parallel: usize,
    /// The outer `run_code` execution's wire facts.
    outer: OuterFacts,
}

impl std::fmt::Debug for DriverLane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DriverLane")
            .field("max_parallel", &self.max_parallel)
            .field("outer", &self.outer)
            .finish_non_exhaustive()
    }
}

impl DriverLane {
    /// Opens the lane and spawns its driver thread.
    #[must_use]
    pub fn open(
        scheduler: Arc<dyn LaneScheduler>,
        effects: Arc<dyn LaneEffects>,
        max_parallel: usize,
        outer: OuterFacts,
    ) -> Arc<Self> {
        let lane = Arc::new(Self {
            state: Mutex::new(LaneState::default()),
            condvar: Condvar::new(),
            scheduler,
            effects,
            max_parallel: max_parallel.max(1),
            outer,
        });
        let driver = {
            let lane = Arc::clone(&lane);
            std::thread::Builder::new()
                .name("fr-ptc-lane".to_owned())
                .spawn(move || lane.drive())
                .ok()
        };
        if let Some(driver) = driver {
            lane.lock().driver = Some(driver);
        }
        lane
    }

    /// The run-scoped binding function for one tool (dsh `binding`).
    #[must_use]
    pub fn bind(self: &Arc<Self>, name: &str, schema: Option<Value>) -> crate::runtime::BindingFn {
        let lane = Arc::clone(self);
        let name = name.to_owned();
        Arc::new(move |wire_id, args| lane.invoke(wire_id, &name, schema.as_ref(), args))
    }

    /// One program binding call: submits the dispatch under its wire
    /// call id, parks the calling thread until the commit pass
    /// resolves it.
    fn invoke(
        &self,
        wire_id: u64,
        name: &str,
        schema: Option<&Value>,
        args: Value,
    ) -> Result<crate::runtime::BindingValue, String> {
        let (tx, rx) = mpsc::channel();
        {
            let mut state = self.lock();
            let aborted = state.aborted.clone();
            if let Some(reason) = aborted {
                return Err(format!(
                    "run_code run is over ({reason}); {name} not dispatched"
                ));
            }
            let sub_call_id = format!("{}:ptc:{}", self.outer.call_id, wire_id);
            let dispatch = Arc::new(Dispatch {
                sub_call_id,
                name: name.to_owned(),
                schema: schema.cloned(),
                // The sibling parse: byte-identical JSON, a separate
                // value, so a tool mutating its args cannot desync the
                // durable record from what it received.
                arguments_logged: args.clone(),
                arguments_dispatched: args,
                settle_tx: Mutex::new(Some(tx)),
                parked: Mutex::new(None),
                settled: AtomicBool::new(false),
                mode: Mutex::new(None),
            });
            state.pending.insert(wire_id, dispatch);
            drop(state);
            self.condvar.notify_all();
        }

        let outcome = rx
            .recv()
            .unwrap_or_else(|_| Err(format!("run_code run is over; {name} tool call abandoned")));
        let aborted = {
            let state = self.lock();
            state.aborted.clone()
        };
        if let Some(reason) = aborted {
            return Err(format!(
                "run_code run is over ({reason}); {name} result discarded"
            ));
        }
        outcome
    }

    /// Marks the run over and cancels every live sub-dispatch without
    /// joining the driver (the outer-token watcher uses this while the
    /// runtime is still unwinding; `finish` performs the join).
    pub fn abort(&self, reason: &str) {
        let tokens = self.mark_aborted(reason);
        for token in tokens {
            self.scheduler.cancel(token);
        }
    }

    /// Declares the run over: queued entries are abandoned, in-flight
    /// bodies are cancelled, and the ordered commit pass drains what
    /// already settled (dsh `runController.abort` + `drainDispatches`).
    pub fn finish(&self, reason: &str) {
        let tokens = self.mark_aborted(reason);
        for token in tokens {
            self.scheduler.cancel(token);
        }
        let driver = self.lock().driver.take();
        if let Some(driver) = driver {
            let _ = driver.join();
        }
        // Every settle event is appended inside the open run: drain
        // the log work before the body returns.
        loop {
            let task = self.lock().log_work.pop_front();
            let Some(task) = task else {
                break;
            };
            let _ = task.join();
        }
    }

    /// First abort reason wins; every started-but-unsettled token leaves
    /// the live list once, for the caller's cancel loop.
    fn mark_aborted(&self, reason: &str) -> Vec<u64> {
        let mut state = self.lock();
        if state.aborted.is_none() {
            state.aborted = Some(reason.to_owned());
        }
        let tokens = std::mem::take(&mut state.live_tokens);
        drop(state);
        self.condvar.notify_all();
        tokens
    }

    /// The single ordered lane (the dsh `drive` loop).
    fn drive(self: &Arc<Self>) {
        loop {
            // Pass 1: the commit cursor takes the head-of-line settled
            // dispatch; the exclusive barrier releases after the
            // call's full pipeline, as under the native loop.
            let commit_head = {
                let mut state = self.lock();
                let head = state.commit.front().cloned();
                let ready = head.is_some_and(|head| head.settled.load(Ordering::Acquire));
                if ready {
                    state.commit.pop_front()
                } else {
                    None
                }
            };
            if let Some(dispatch) = commit_head {
                let was_exclusive = dispatch
                    .mode
                    .lock()
                    .is_ok_and(|mode| *mode == Some(Mode::Exclusive));
                self.commit_dispatch(&dispatch);
                if was_exclusive {
                    self.lock().exclusive_active = false;
                }
                self.condvar.notify_all();
                continue;
            }

            // Pass 2: the next queued entry — abandon it when the run
            // is over, else classify at start time (the lazy
            // reclassification) and start it when the capacity allows.
            let (head, aborted): (Option<(u64, Arc<Dispatch>)>, Option<String>) = {
                let state = self.lock();
                (
                    state
                        .pending
                        .first_key_value()
                        .map(|(wire_id, dispatch)| (*wire_id, Arc::clone(dispatch))),
                    state.aborted.clone(),
                )
            };
            let Some((wire_id, dispatch)) = head else {
                // Nothing queued. The lane idles until a new
                // submission arrives (the run lives) or, once the run
                // is over, the drained queues let the driver end and
                // `finish` join it (the dsh per-wakeup `drive`
                // folding: quiescence ends the lane only after the
                // abort arm fired).
                let done = {
                    let state = self.lock();
                    state.aborted.is_some() && state.commit.is_empty() && state.in_flight == 0
                };
                if done {
                    return;
                }
                let mut state = self.lock();
                state = self
                    .condvar
                    .wait(state)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                drop(state);
                continue;
            };
            if let Some(reason) = aborted {
                self.abandon(&dispatch, &reason);
                continue;
            }
            if wire_id != self.lock().expected {
                // A later call arrived before its predecessor; the
                // runtime guarantees the gap fills (dense ids), so the
                // lane waits rather than reorder the starts.
                let mut state = self.lock();
                state = self
                    .condvar
                    .wait(state)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                drop(state);
                continue;
            }
            let classified = self.scheduler.execution_mode(
                self.outer.agent.as_deref(),
                &dispatch.name,
                &dispatch.arguments_dispatched,
                self.outer.tool_step,
            );
            if self.admit_start(&dispatch, classified) {
                self.start(&dispatch);
                self.condvar.notify_all();
                continue;
            }
            // The pool is full (or an exclusive call holds the
            // barrier): park until a body settles or the abort fires —
            // the body threads and `finish` notify.
            {
                let mut state = self.lock();
                state = self
                    .condvar
                    .wait(state)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                drop(state);
            }
        }
    }

    /// Tries to admit the head-of-line dispatch under its fresh
    /// classification: records the start mode, moves the entry to the
    /// commit line, and advances the dense-id watermark. False means
    /// the capacity is closed (the caller parks).
    fn admit_start(&self, dispatch: &Arc<Dispatch>, classified: Mode) -> bool {
        let mut state = self.lock();
        // Re-validate under the lock: the abort arm may have fired
        // while the classifier ran.
        if state.aborted.is_some() {
            drop(state);
            return true;
        }
        let pool_free = if classified == Mode::Exclusive {
            state.in_flight == 0
        } else {
            state.in_flight < self.max_parallel
        };
        let capacity = !state.exclusive_active && pool_free;
        if capacity {
            if classified == Mode::Exclusive {
                state.exclusive_active = true;
            }
            *dispatch
                .mode
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(classified);
            state.pending.pop_first();
            state.expected += 1;
            state.commit.push_back(Arc::clone(dispatch));
        }
        drop(state);
        capacity
    }

    /// Abandons one queued dispatch unlogged (the dsh `abandon`
    /// arm: the program's await rejects with the run-over reason).
    fn abandon(&self, dispatch: &Arc<Dispatch>, reason: &str) {
        {
            let mut state = self.lock();
            state.pending.pop_first();
        }
        let sender = dispatch
            .settle_tx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(tx) = sender {
            let _ = tx.send(Err(format!(
                "run_code run is over ({reason}); {} tool call abandoned",
                dispatch.name
            )));
        }
        self.condvar.notify_all();
    }

    /// The ordered start stage: the dispatch-start append plus the
    /// prepare gate run INSIDE the lane (the next entry's pre-execute
    /// waits for this resolution, as under the native scheduler);
    /// only the launched body below overlaps.
    fn start(self: &Arc<Self>, dispatch: &Arc<Dispatch>) {
        self.effects.append_event(
            "tool/ptc-dispatch-start",
            json!({
                "rootCallId": self.outer.root_call_id,
                "parentCallId": self.outer.call_id,
                "subCallId": dispatch.sub_call_id,
                "name": dispatch.name,
                "arguments": dispatch.arguments_logged,
            }),
        );
        let mut call = json!({
            "call_id": dispatch.sub_call_id,
            "root_call_id": self.outer.root_call_id,
            "name": dispatch.name,
            "arguments": dispatch.arguments_dispatched,
            "parent": self.outer.token,
        });
        if let Some(schema) = &dispatch.schema {
            call["schema"] = schema.clone();
        }
        if let Some(agent) = &self.outer.agent {
            call["agent"] = json!(agent);
        }
        if let Some(tool_step) = self.outer.tool_step {
            call["tool_step"] = json!(tool_step);
        }
        let prepared = self.scheduler.prepare(&call);
        let prepared = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                // A transport-class prepare failure settles the program
                // and parks a synthetic error so the commit cursor
                // never parks (fail closed, never a lost wake-up).
                self.park_prepare_failure(dispatch, &error);
                return;
            }
        };
        match prepared {
            Prepared::Dispatch { exec } => {
                let token = exec.get("token").and_then(Value::as_u64).unwrap_or(0);
                {
                    let mut state = self.lock();
                    state.in_flight += 1;
                    state.live_tokens.push(token);
                }
                let lane = Arc::clone(self);
                let body = Arc::clone(dispatch);
                let _spawned = std::thread::Builder::new()
                    .name("fr-ptc-lane-body".to_owned())
                    .spawn(move || {
                        let settle = lane.scheduler.dispatch_wait(token);
                        let (needs_post, result) = match settle {
                            Ok(settle) => (settle.needs_post, settle.result),
                            Err(error) => (
                                false,
                                json!({
                                    "kind": "failure",
                                    "error": { "name": "Error", "code": "EXECUTION_FAILED", "message": error },
                                    "content": [],
                                    "additionalContexts": [],
                                }),
                            ),
                        };
                        {
                            let mut parked = body
                                .parked
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            *parked = Some((needs_post, exec, result));
                        }
                        body.settled.store(true, Ordering::Release);
                        {
                            let mut state = lane.lock();
                            state.in_flight = state.in_flight.saturating_sub(1);
                            state.live_tokens.retain(|live| *live != token);
                        }
                        lane.condvar.notify_all();
                    })
                    .ok();
            }
            Prepared::PostResult { exec, result } => {
                {
                    let mut parked = dispatch
                        .parked
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    *parked = Some((true, exec, result));
                }
                dispatch.settled.store(true, Ordering::Release);
            }
            Prepared::FinalResult { exec, result } => {
                {
                    let mut parked = dispatch
                        .parked
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    *parked = Some((false, exec, result));
                }
                dispatch.settled.store(true, Ordering::Release);
            }
        }
    }

    /// Parks the synthetic prepare-failure outcome (the commit
    /// cursor drains it like a settled body).
    fn park_prepare_failure(&self, dispatch: &Arc<Dispatch>, error: &str) {
        let result = json!({
            "kind": "failure",
            "error": { "name": "Error", "code": "EXECUTION_FAILED", "message": error },
            "content": [],
            "additionalContexts": [],
        });
        {
            let mut parked = dispatch
                .parked
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *parked = Some((false, Value::Null, result));
        }
        dispatch.settled.store(true, Ordering::Release);
        self.condvar.notify_all();
    }

    /// The ordered commit stage: post-execute (or the terminal pass),
    /// the context deferral, the program settle, and the tracked
    /// settle-event append (the dsh `commit` pass, in order).
    fn commit_dispatch(self: &Arc<Self>, dispatch: &Arc<Dispatch>) {
        let parked = dispatch
            .parked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let Some((needs_post, exec, settle_result)) = parked else {
            return;
        };
        let token = exec.get("token").and_then(Value::as_u64).unwrap_or(0);
        let finalized = if needs_post {
            self.scheduler.finalize(token, &settle_result)
        } else {
            self.scheduler.finish(token, &settle_result)
        };
        let result = finalized.unwrap_or_else(|error| {
            json!({
                "kind": "failure",
                "error": { "name": "Error", "code": "EXECUTION_FAILED", "message": error },
                "content": [],
                "additionalContexts": [],
            })
        });
        let is_error = result.get("kind").and_then(Value::as_str) != Some("success");

        // Post-execute: image results ride a deferred user message,
        // additional contexts pass through, and only a successful
        // result may conclude the turn.
        if !is_error {
            self.defer_result_contexts(&result);
        }

        // The program gets its value NOW; the settle-event append is
        // tracked side work, drained at run settlement.
        let outcome = Dispatch::outcome(&result);
        let sender = dispatch
            .settle_tx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(tx) = sender {
            let _ = tx.send(outcome);
        }

        if self.outer.agent.is_some() {
            let lane = Arc::clone(self);
            let dispatch = Arc::clone(dispatch);
            let task = std::thread::Builder::new()
                .name("fr-ptc-lane-log".to_owned())
                .spawn(move || {
                    let content: Vec<Value> = result
                        .get("content")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    let shaped = lane.effects.shape_dispatch_log(&json!({
                        "exec": exec,
                        "subCallId": dispatch.sub_call_id,
                        "name": dispatch.name,
                        "isError": is_error,
                        "content": content,
                    }));
                    let logged_content = shaped.unwrap_or(content);
                    let mut data = json!({
                        "rootCallId": lane.outer.root_call_id,
                        "parentCallId": lane.outer.call_id,
                        "subCallId": dispatch.sub_call_id,
                        "name": dispatch.name,
                        "arguments": dispatch.arguments_logged,
                        "isError": is_error,
                        "content": logged_content,
                    });
                    if let Some(meta) = result.get("meta") {
                        data["meta"] = meta.clone();
                    }
                    if let Some(error) = result.get("error") {
                        data["error"] = error.clone();
                    }
                    lane.effects.append_event("tool/ptc-dispatch", data);
                })
                .ok();
            if let Some(task) = task {
                self.lock().log_work.push_back(task);
            }
            // Backpressure on pending event-append tasks: each task
            // retains a full result while a slow backend stores it, so
            // the pool cap bounds their count; beyond the cap the
            // ordered lane drains the oldest before further starts.
            loop {
                let front = {
                    let mut state = self.lock();
                    if state.log_work.len() > self.max_parallel {
                        state.log_work.pop_front()
                    } else {
                        None
                    }
                };
                let Some(task) = front else {
                    break;
                };
                let _ = task.join();
            }
        }
    }

    /// The lock recovery (lane closures run outside the lock; a panic
    /// is contained by the join arms).
    fn lock(&self) -> std::sync::MutexGuard<'_, LaneState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Defers one successful result's additional contexts and turn
    /// conclusion (dsh `commit`'s deferral arm; image context deferral is
    /// decided by the bridge after program-image substitution).
    fn defer_result_contexts(&self, result: &Value) {
        let contexts: Vec<Value> = result
            .get("additionalContexts")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if !contexts.is_empty() {
            self.effects.defer_contexts(contexts, false);
        }
        if result.get("concludesTurn").and_then(Value::as_bool) == Some(true) {
            self.effects.defer_contexts(Vec::new(), true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    /// One manual-release gate (the held body stand-in).
    #[derive(Debug, Clone, Default)]
    struct Release(Arc<(Mutex<bool>, Condvar)>);

    impl Release {
        fn wait(&self) {
            let (flag, condvar) = &*self.0;
            let mut guard = flag
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            while !*guard {
                guard = condvar
                    .wait(guard)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
            drop(guard);
        }

        fn fire(&self) {
            let (flag, condvar) = &*self.0;
            *flag
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = true;
            condvar.notify_all();
        }
    }

    /// The gate table: one mutex owns both the map and the started
    /// order, one condvar wakes waiters (no nested locks, no sleeps).
    #[derive(Debug, Default)]
    struct GateTable {
        inner: Arc<(Mutex<GateState>, Condvar)>,
    }

    #[derive(Debug, Default)]
    struct GateState {
        /// The registered gates by execution token.
        gates: HashMap<u64, Release>,
        /// The dispatch-wait call order.
        started: Vec<String>,
        /// The preparation order (tokens in prepare order).
        prepared: Vec<u64>,
    }

    impl GateTable {
        fn new() -> Self {
            Self::default()
        }

        fn lock(&self) -> std::sync::MutexGuard<'_, GateState> {
            self.inner
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        }

        fn notify(&self) {
            self.inner.1.notify_all();
        }

        /// Waits until `started` reaches `len`, with a 5s deadline.
        fn wait_started(&self, len: usize) {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut state = self.lock();
            while state.started.len() < len {
                let remaining = deadline.saturating_duration_since(Instant::now());
                assert!(
                    !remaining.is_zero(),
                    "timed out waiting for {len} bodies (saw {})",
                    state.started.len()
                );
                let (guard, _) = self
                    .inner
                    .1
                    .wait_timeout(state, remaining)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                state = guard;
            }
            drop(state);
        }

        /// Waits until the gate for `token` registers, with a 5s
        /// deadline, and returns it.
        fn wait_gate(&self, token: u64) -> Release {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut state = self.lock();
            let gate = loop {
                if let Some(gate) = state.gates.get(&token) {
                    break gate.clone();
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                assert!(!remaining.is_zero(), "no gate registered for token {token}");
                let (guard, _) = self
                    .inner
                    .1
                    .wait_timeout(state, remaining)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                state = guard;
            };
            drop(state);
            gate
        }

        /// Registers and fires a gate (idempotent per token).
        fn release(&self, token: u64) {
            let gate = {
                let mut state = self.lock();
                let gate = Release::default();
                state.gates.insert(token, gate.clone());
                drop(state);
                self.notify();
                gate
            };
            gate.fire();
        }

        fn started_snapshot(&self) -> Vec<String> {
            self.lock().started.clone()
        }

        fn started_len(&self) -> usize {
            self.lock().started.len()
        }
    }

    /// The scripted scheduler: a classification table, a per-tool
    /// prepare kind, and the gate table the test drives by hand.
    #[derive(Debug)]
    struct FakeScheduler {
        next_token: Mutex<u64>,
        modes: Mutex<HashMap<String, Mode>>,
        kinds: Mutex<HashMap<String, u8>>,
        table: GateTable,
        finalized: Mutex<Vec<(u64, bool)>>,
        cancels: Mutex<Vec<u64>>,
    }

    impl FakeScheduler {
        fn new() -> Self {
            Self {
                next_token: Mutex::new(0),
                modes: Mutex::new(HashMap::new()),
                kinds: Mutex::new(HashMap::new()),
                table: GateTable::new(),
                finalized: Mutex::new(Vec::new()),
                cancels: Mutex::new(Vec::new()),
            }
        }

        fn set(&self, tool: &str, mode: Mode, kind: u8) {
            self.modes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(tool.to_owned(), mode);
            self.kinds
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(tool.to_owned(), kind);
        }

        fn wait_started(&self, len: usize) {
            self.table.wait_started(len);
        }

        fn release(&self, token: u64) {
            self.table.release(token);
        }

        fn started_snapshot(&self) -> Vec<String> {
            self.table.started_snapshot()
        }

        fn started_len(&self) -> usize {
            self.table.started_len()
        }
    }

    impl LaneScheduler for FakeScheduler {
        fn prepare(&self, call: &Value) -> Result<Prepared, String> {
            let name = call
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let token = {
                let mut next = self
                    .next_token
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                *next += 1;
                *next
            };
            self.table.lock().prepared.push(token);
            let exec = json!({
                "token": token,
                "callId": call.get("callId").cloned().unwrap_or(Value::Null),
            });
            let kind = self
                .kinds
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(&name)
                .copied()
                .unwrap_or(0);
            match kind {
                1 => Ok(Prepared::PostResult {
                    exec,
                    result: success(&json!(format!("post-{name}"))),
                }),
                2 => Ok(Prepared::FinalResult {
                    exec,
                    result: success(&json!(format!("final-{name}"))),
                }),
                3 => Ok(Prepared::FinalResult {
                    exec,
                    result: json!({
                        "kind": "success",
                        "value": "shot",
                        "content": [
                            { "type": "text", "text": "see" },
                            { "type": "image", "data": "img" },
                        ],
                        "additionalContexts": [ { "note": "context" } ],
                        "concludesTurn": true,
                    }),
                }),
                4 => Ok(Prepared::FinalResult {
                    exec,
                    result: json!({
                        "kind": "failure",
                        "error": { "name": "Error", "code": "EXECUTION_FAILED", "message": "nope" },
                        "content": [],
                        "additionalContexts": [],
                    }),
                }),
                _ => Ok(Prepared::Dispatch { exec }),
            }
        }

        fn dispatch_wait(&self, token: u64) -> Result<Settle, String> {
            {
                let mut state = self.table.lock();
                state.started.push(format!("body-{token}"));
                drop(state);
                self.table.notify();
            }
            let gate = self.table.wait_gate(token);
            gate.wait();
            Ok(Settle {
                needs_post: false,
                result: success(&json!(format!("body-{token}"))),
            })
        }

        fn finalize(&self, token: u64, result: &Value) -> Result<Value, String> {
            self.finalized
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((token, true));
            Ok(result.clone())
        }

        fn finish(&self, token: u64, result: &Value) -> Result<Value, String> {
            self.finalized
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((token, false));
            Ok(result.clone())
        }

        fn execution_mode(
            &self,
            _agent: Option<&str>,
            name: &str,
            _arguments: &Value,
            _tool_step: Option<u64>,
        ) -> Mode {
            self.modes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(name)
                .copied()
                .unwrap_or(Mode::Exclusive)
        }

        fn cancel(&self, token: u64) {
            self.cancels
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(token);
        }
    }

    /// The scripted effects face.
    #[derive(Debug)]
    struct FakeEffects {
        events: Mutex<Vec<(String, Value)>>,
        defers: Mutex<Vec<(Vec<Value>, bool)>>,
        shape: Mutex<Result<Vec<Value>, String>>,
    }

    impl Default for FakeEffects {
        fn default() -> Self {
            Self {
                events: Mutex::new(Vec::new()),
                defers: Mutex::new(Vec::new()),
                shape: Mutex::new(Ok(Vec::new())),
            }
        }
    }

    impl LaneEffects for FakeEffects {
        fn append_event(&self, event_type: &str, data: Value) {
            self.events
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((event_type.to_owned(), data));
        }

        fn shape_dispatch_log(&self, _dispatch: &Value) -> Result<Vec<Value>, String> {
            self.shape
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        }

        fn defer_contexts(&self, contexts: Vec<Value>, concludes_turn: bool) {
            self.defers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((contexts, concludes_turn));
        }
    }

    /// A successful tool result with the given value.
    fn success(value: &Value) -> Value {
        json!({
            "kind": "success",
            "value": value,
            "content": [{ "type": "text", "text": "ok" }],
            "additionalContexts": [],
            "concludesTurn": false,
        })
    }

    /// The dispatch-start event names in append order.
    fn dispatch_start_names(effects: &FakeEffects) -> Vec<String> {
        let events = effects
            .events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let names: Vec<String> = events
            .iter()
            .filter(|(kind, _)| kind == "tool/ptc-dispatch-start")
            .map(|(_, data)| {
                data.get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect();
        drop(events);
        names
    }

    fn facts() -> OuterFacts {
        OuterFacts {
            token: 77,
            root_call_id: "root-1".to_owned(),
            tool_step: None,
            call_id: "call-1".to_owned(),
            agent: Some("agent-1".to_owned()),
        }
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "the queue-order scenario drives all eleven submissions in one scripted sequence"
    )]
    fn queued_calls_start_in_order() {
        let scheduler = Arc::new(FakeScheduler::new());
        for index in 1..=11 {
            scheduler.set(&format!("t{index}"), Mode::Parallel, 0);
        }
        let effects = Arc::new(FakeEffects::default());
        let lane = DriverLane::open(
            Arc::clone(&scheduler) as Arc<dyn LaneScheduler>,
            Arc::clone(&effects) as Arc<dyn LaneEffects>,
            10,
            facts(),
        );

        // Submit eleven binding calls; the overlap cap is ten.
        let mut handles = Vec::new();
        for index in 1..=11 {
            let lane = Arc::clone(&lane);
            handles.push(std::thread::spawn(move || {
                lane.bind(&format!("t{index}"), None)(
                    u64::try_from(index).unwrap_or(1),
                    json!({ "n": index }),
                )
            }));
        }
        scheduler.wait_started(10);
        {
            // The body threads record their own scheduling order (not
            // the contract); the ordered contract rides the
            // dispatch-start events, asserted below.
            let mut started = scheduler.started_snapshot();
            started.sort_by_key(|entry| {
                entry
                    .strip_prefix("body-")
                    .and_then(|digits| digits.parse::<u64>().ok())
                    .unwrap_or(u64::MAX)
            });
            assert_eq!(
                started,
                (1..=10)
                    .map(|token| format!("body-{token}"))
                    .collect::<Vec<_>>(),
                "exactly the first ten bodies started"
            );
        }
        // The eleventh parks: the pool is full.
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(
            scheduler.started_len(),
            10,
            "the eleventh waits for a free slot"
        );
        {
            let starts = dispatch_start_names(&effects);
            assert_eq!(
                starts,
                (1..=10)
                    .map(|index| format!("t{index}"))
                    .collect::<Vec<_>>(),
                "dispatch-start appends in slot-gain order"
            );
        }
        {
            // The start record carries the dsh field set verbatim
            // (dsh ptc.ts appends rootCallId/parentCallId/subCallId/
            // name/arguments — the session contract's 触发 clause).
            let first = {
                let events = effects
                    .events
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                events
                    .iter()
                    .find(|(kind, data)| {
                        kind == "tool/ptc-dispatch-start" && data["name"] == json!("t1")
                    })
                    .map(|(_, data)| data.clone())
            }
            .expect("the t1 start record appends");
            assert_eq!(first["rootCallId"], json!("root-1"));
            assert_eq!(first["parentCallId"], json!("call-1"));
            assert_eq!(first["subCallId"], json!("call-1:ptc:1"));
            assert_eq!(first["arguments"], json!({ "n": 1 }));
        }

        // Completing one body frees its slot: the eleventh starts and
        // its dispatch-start appends after the first ten.
        for token in 1..=10 {
            scheduler.release(u64::try_from(token).unwrap_or(1));
        }
        scheduler.wait_started(11);
        {
            let starts = dispatch_start_names(&effects);
            assert_eq!(starts.len(), 11);
            assert_eq!(starts[10], "t11", "the eleventh starts last, in order");
        }
        scheduler.release(11);

        // Every binding resolves when its commit pass runs, ahead of
        // the run settlement; the joins land first, then the lane
        // closes (production order: `execute` returns only after the
        // program settled, and the bridge finishes the lane after).
        for (index, handle) in handles.into_iter().enumerate() {
            let outcome = handle.join().expect("the binding thread joins");
            assert_eq!(
                outcome,
                Ok(crate::runtime::BindingValue::new(json!(format!(
                    "body-{}",
                    index + 1
                )))),
                "the program receives each settled value"
            );
        }
        lane.finish("run_code settled");
        assert!(
            scheduler
                .cancels
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_empty(),
            "every body completed before the run settled"
        );
    }

    #[test]
    fn dispatch_log_error_falls_back() {
        let scheduler = Arc::new(FakeScheduler::new());
        scheduler.set("boom", Mode::Exclusive, 2);
        let effects = Arc::new(FakeEffects {
            shape: Mutex::new(Err("dispatch-log endpoint dead".to_owned())),
            ..FakeEffects::default()
        });
        let lane = DriverLane::open(
            scheduler,
            Arc::clone(&effects) as Arc<dyn LaneEffects>,
            10,
            facts(),
        );

        let outcome = lane.bind("boom", None)(1, json!({ "x": 1 }));
        assert_eq!(
            outcome,
            Ok(crate::runtime::BindingValue::new(json!("final-boom")))
        );
        lane.finish("run_code settled");

        let events = effects
            .events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dispatch = events
            .iter()
            .find(|(kind, _)| kind == "tool/ptc-dispatch")
            .expect("the settle record appends")
            .clone();
        drop(events);
        // The dead endpoint is contained: the durable copy carries the
        // settled content verbatim and the program was unaffected.
        assert_eq!(
            dispatch.1["content"],
            json!([{ "type": "text", "text": "ok" }]),
            "the contained fallback keeps the original content: {dispatch:?}"
        );
        assert_eq!(dispatch.1["isError"], json!(false));
        assert_eq!(dispatch.1["subCallId"], json!("call-1:ptc:1"));
        assert_eq!(dispatch.1["parentCallId"], json!("call-1"));
        assert_eq!(dispatch.1["rootCallId"], json!("root-1"));
    }

    #[test]
    fn image_result_defers_context() {
        let scheduler = Arc::new(FakeScheduler::new());
        scheduler.set("pic", Mode::Exclusive, 3);
        scheduler.set("fail", Mode::Exclusive, 4);
        let effects = Arc::new(FakeEffects::default());
        let lane = DriverLane::open(
            scheduler,
            Arc::clone(&effects) as Arc<dyn LaneEffects>,
            10,
            facts(),
        );

        let ok = lane.bind("pic", None)(1, json!({}));
        assert_eq!(ok, Ok(crate::runtime::BindingValue::new(json!("shot"))));
        // A failing sub-call resolves the program with the error text
        // and defers nothing.
        let bad = lane.bind("fail", None)(2, json!({}));
        assert_eq!(bad, Err("nope".to_owned()));
        lane.finish("run_code settled");

        let defers = effects
            .defers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let defers_snapshot = defers.clone();
        drop(defers);
        let defers = defers_snapshot;
        assert_eq!(
            defers.len(),
            2,
            "context + conclusion, and nothing from the failure: {defers:?}"
        );
        assert_eq!(defers[0].0, vec![json!({ "note": "context" })]);
        assert!(!defers[0].1);
        assert_eq!(defers[1].0, Vec::<Value>::new());
        assert!(defers[1].1, "only a successful result concludes the turn");
    }
}
