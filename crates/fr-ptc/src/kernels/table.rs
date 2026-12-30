// Rust guideline compliant 2026-12-30
//! The per-session retained kernel table (dsh `InMemoryExecution`).

use super::{
    Arc, ExecSeams, HashMap, Kernel, Mutex, PersistentRunError, PolicyWatch, PtcConfig, RunOutcome,
    RunSpec,
};

/// The state-lost observer callback type.
type StateLostCallback = Arc<dyn Fn(&str) + Send + Sync>;

/// The per-session retained kernel table (dsh `InMemoryExecution`,
/// persistent.ts lines 283-375).
pub struct InMemoryExecution {
    config: PtcConfig,
    seams: Arc<dyn ExecSeams>,
    watch: Arc<PolicyWatch>,
    inner: Mutex<TableInner>,
    state_lost: Mutex<Option<StateLostCallback>>,
}

impl std::fmt::Debug for InMemoryExecution {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InMemoryExecution").finish_non_exhaustive()
    }
}

/// The table state.
#[derive(Debug, Default)]
struct TableInner {
    /// The retained kernels by owner id.
    owners: HashMap<String, Arc<Kernel>>,
    /// Every live kernel (owner-bound and in-flight ownerless).
    kernels: Vec<Arc<Kernel>>,
    /// Owners whose current environment's state-lost notification was sent.
    notified: std::collections::HashSet<String>,
    /// The disposal flag: no new runs, everything disposed.
    disposed: bool,
}

impl InMemoryExecution {
    /// Opens one empty table.
    #[must_use]
    pub fn new(config: PtcConfig, seams: Arc<dyn ExecSeams>, watch: Arc<PolicyWatch>) -> Self {
        Self {
            config,
            seams,
            watch,
            inner: Mutex::new(TableInner::default()),
            state_lost: Mutex::new(None),
        }
    }

    /// Installs the state-lost observer (dsh `ptc-runtime/state-lost`).
    pub fn set_state_lost(&self, callback: StateLostCallback) {
        if let Ok(mut slot) = self.state_lost.lock() {
            *slot = Some(callback);
        }
    }

    /// Emits one owner's state-lost notification at most once per environment.
    fn notify_state_lost(&self, owner: &str) {
        let first = {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            inner.notified.insert(owner.to_owned())
        };
        if !first {
            return;
        }
        let callback = self.state_lost.lock().ok().and_then(|slot| slot.clone());
        if let Some(callback) = callback {
            callback(owner);
        }
    }

    /// The policy watch (the bridge's per-call prologue waits on it).
    #[must_use]
    pub fn watch(&self) -> Arc<PolicyWatch> {
        Arc::clone(&self.watch)
    }

    /// Evaluates one resolved program, retaining state per owner (dsh
    /// `InMemoryExecution.run` plus the fr M1 agent-liveness release).
    ///
    /// # Errors
    ///
    /// The persistent refusal family: disposal, unresolved inputs, the
    /// release-before-policy-switch rule, and the single-concurrency
    /// gate.
    #[expect(
        clippy::too_many_lines,
        reason = "the admission, retirement, and dispatch sequence reads as one flow"
    )]
    pub fn run(
        &self,
        spec: &RunSpec,
        owner: Option<&str>,
        agent_live: Option<&dyn Fn(&str) -> bool>,
    ) -> Result<RunOutcome, PersistentRunError> {
        {
            let disposed = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .disposed;
            if disposed {
                return Err(PersistentRunError::RunAfterDisposal);
            }
        }
        if !spec.cwd.is_absolute()
            || spec
                .timeout_ms
                .is_some_and(|timeout| !crate::config::is_safe_integer(timeout) || timeout <= 0.0)
        {
            return Err(PersistentRunError::UnresolvedInputs);
        }
        let mut kernel: Option<Arc<Kernel>> = owner.and_then(|owner| {
            self.inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .owners
                .get(owner)
                .cloned()
        });
        if let Some(existing) = &kernel {
            existing.assert_idle()?;
            if !existing.is_closed() && !existing.policy_matches(&spec.policy) {
                if existing.policy().session_id != spec.policy.session_id {
                    return Err(PersistentRunError::ReleaseBeforeSwitch);
                }
                let was_ready = existing.was_ready();
                existing.dispose();
                if let Some(owner) = owner {
                    let mut inner = self
                        .inner
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    inner.owners.remove(owner);
                    inner.kernels.retain(|live| !Arc::ptr_eq(live, existing));
                    drop(inner);
                    if was_ready {
                        self.notify_state_lost(owner);
                    }
                }
                kernel = None;
            }
        }
        // The M1 agent-disposal equivalent: no event exists, so
        // admission checks liveness lazily and releases dead owners.
        if let Some(agent) = owner.filter(|_| kernel.is_some())
            && let Some(live) = agent_live
            && !live(agent)
        {
            self.release(agent);
            kernel = None;
        }
        let replacing_closed_ready = kernel
            .as_ref()
            .is_some_and(|existing| existing.is_closed() && existing.was_ready());
        let kernel = match kernel {
            Some(kernel) if !kernel.is_closed() => kernel,
            _ => {
                if replacing_closed_ready && let Some(owner) = owner {
                    self.notify_state_lost(owner);
                }
                let kernel = Arc::new(Kernel::new(
                    self.config.clone(),
                    spec.policy.clone(),
                    Arc::clone(&self.seams),
                ));
                let registration = {
                    let kernel = Arc::clone(&kernel);
                    self.watch.register(
                        spec.policy.session_id.as_deref(),
                        &spec.policy.mode,
                        Box::new(move || kernel.dispose()),
                    )
                };
                kernel.attach_registration(registration);
                let mut inner = self
                    .inner
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some(owner) = owner {
                    inner.owners.insert(owner.to_owned(), Arc::clone(&kernel));
                    inner.notified.remove(owner);
                }
                inner.kernels.push(Arc::clone(&kernel));
                kernel
            }
        };
        let outcome = kernel.run(spec, owner.is_none());
        if let Some(owner) = owner
            && kernel.is_closed()
        {
            let was_ready = kernel.was_ready();
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            inner.owners.remove(owner);
            inner.kernels.retain(|live| !Arc::ptr_eq(live, &kernel));
            drop(inner);
            if was_ready {
                self.notify_state_lost(owner);
            }
        }
        if owner.is_none() {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            inner.kernels.retain(|live| !Arc::ptr_eq(live, &kernel));
        }
        Ok(outcome)
    }

    /// The owner's kernel, when one is retained (test inspection).
    #[cfg(test)]
    pub(super) fn kernel_of(&self, owner: &str) -> Option<Arc<Kernel>> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .owners
            .get(owner)
            .cloned()
    }

    /// Releases one owner's retained process and awaits its cleanup
    /// (dsh `InMemoryExecution.release`).
    pub fn release(&self, owner: &str) {
        let kernel = {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            inner.owners.remove(owner)
        };
        if let Some(kernel) = kernel {
            let was_ready = kernel.was_ready();
            kernel.dispose();
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            inner.kernels.retain(|live| !Arc::ptr_eq(live, &kernel));
            drop(inner);
            if was_ready {
                self.notify_state_lost(owner);
            }
        }
    }

    /// Disposes every retained kernel and refuses future runs (dsh
    /// `InMemoryExecution`'s disposal effect).
    pub fn dispose(&self) {
        let kernels: Vec<Arc<Kernel>> = {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            inner.disposed = true;
            inner.owners.clear();
            std::mem::take(&mut inner.kernels)
        };
        for kernel in kernels {
            kernel.dispose();
        }
        self.watch.dispose();
    }
}
