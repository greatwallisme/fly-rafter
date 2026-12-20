//! Shared host-vtable link support for Fly Rafter plugin shells.
//!
//! One copied [`HostExports`] vtable, callable from any plugin-owned
//! thread until this activation's `teardown` returns. The `Send`/`Sync`
//! safety argument lives here once; every shell links this rlib instead
//! of duplicating its own `HostLink` and `unsafe impl`s.
//!
//! The crate depends only on `dougong-abi` (the ABI contract) and
//! `fr-wire` (the shared out-buffer constants and `call_growable` loop).

use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_INACTIVE, STATUS_OK};
use fr_wire::outbound::{MAX_REPLY_CAPACITY, call_growable};

/// The copied host vtable (the v3 contract keeps it callable from any
/// plugin-owned thread until this activation's teardown returns).
#[derive(Clone, Copy)]
pub struct Vtable(pub HostExports);

impl std::fmt::Debug for Vtable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Vtable").finish_non_exhaustive()
    }
}

// SAFETY: the ABI vtable contract states every entry is callable from any
// plugin thread, concurrently, with host-side panic containment; the copy
// stays valid until this activation's `teardown` returns and the shell
// joins every thread holding a copy before then.
unsafe impl Send for Vtable {}

// SAFETY: sharing one copy across threads only ever issues concurrent
// vtable calls, which the same contract explicitly allows.
unsafe impl Sync for Vtable {}

/// The production link over one copied vtable.
#[derive(Clone, Copy)]
pub struct HostLink {
    /// The copied vtable.
    pub vtable: Vtable,
}

impl std::fmt::Debug for HostLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostLink").finish_non_exhaustive()
    }
}

/// Why one vtable `require` call did not produce a reply.
enum RequireFailure {
    /// The host kept answering `STATUS_CAPACITY` through the 16 MiB ceiling.
    Capacity,
    /// A terminal non-OK host status with its reply/detail bytes.
    Host(i32, Vec<u8>),
}

impl HostLink {
    /// Wraps a vtable copied at `setup`.
    #[must_use]
    pub const fn new(host: HostExports) -> Self {
        Self {
            vtable: Vtable(host),
        }
    }

    /// Wraps an existing [`Vtable`].
    #[must_use]
    pub const fn from_vtable(vtable: Vtable) -> Self {
        Self { vtable }
    }

    /// The underlying copied vtable.
    #[must_use]
    pub const fn as_vtable(&self) -> Vtable {
        self.vtable
    }

    /// Performs one synchronous cross-plugin call (growable buffer
    /// protocol through [`call_growable`]).
    ///
    /// # Errors
    ///
    /// Returns the host refusal status plus its reply detail, or the
    /// unified out-buffer ceiling text when the reply cannot fit.
    pub fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        self.require_inner(
            service,
            method,
            payload,
            fr_wire::outbound::INITIAL_REPLY_CAPACITY,
        )
    }

    /// Alias of [`Self::require`] kept for call sites that named the raw
    /// byte face explicitly.
    ///
    /// # Errors
    ///
    /// Returns the host refusal status plus its reply detail, or the
    /// unified out-buffer ceiling text when the reply cannot fit.
    pub fn require_raw(
        &self,
        service: &str,
        method: u32,
        payload: &[u8],
    ) -> Result<Vec<u8>, String> {
        self.require(service, method, payload)
    }

    /// The require leg over an explicit initial capacity (sized from a
    /// request length for known-large replies).
    ///
    /// # Errors
    ///
    /// Returns the host refusal status plus its reply detail, or the
    /// unified out-buffer ceiling text when the reply cannot fit.
    pub fn require_with_initial(
        &self,
        service: &str,
        method: u32,
        payload: &[u8],
        initial_capacity: usize,
    ) -> Result<Vec<u8>, String> {
        self.require_inner(service, method, payload, initial_capacity)
    }

    fn require_inner(
        &self,
        service: &str,
        method: u32,
        payload: &[u8],
        initial_capacity: usize,
    ) -> Result<Vec<u8>, String> {
        let failure = if initial_capacity <= fr_wire::outbound::INITIAL_REPLY_CAPACITY {
            call_growable(|buffer| self.call_require(service, method, payload, buffer)).map_err(
                |(status, bytes)| {
                    if status == STATUS_CAPACITY && bytes.is_empty() {
                        RequireFailure::Capacity
                    } else {
                        RequireFailure::Host(status, bytes)
                    }
                },
            )
        } else {
            Self::call_growable_from(initial_capacity, |buffer| {
                self.call_require(service, method, payload, buffer)
            })
        };
        failure.map_err(|failure| match failure {
            RequireFailure::Capacity => format!(
                "require {service}.{method}: reply still exceeds {MAX_REPLY_CAPACITY} bytes"
            ),
            RequireFailure::Host(status, bytes) => format!(
                "require {service}.{method} failed with host status {status}: {}",
                String::from_utf8_lossy(&bytes)
            ),
        })
    }

    /// Calls one service method and preserves the host status and raw error
    /// body (the structured-code carrier for remote bridges).
    ///
    /// # Errors
    ///
    /// Returns `(status, bytes)` on a terminal failure; a ceiling refusal
    /// preserves the historical `STATUS_FAILED` + detail shape.
    pub fn require_status(
        &self,
        service: &str,
        method: u32,
        payload: &[u8],
    ) -> Result<Vec<u8>, (i32, Vec<u8>)> {
        call_growable(|buffer| self.call_require(service, method, payload, buffer)).map_err(
            |(status, bytes)| {
                if status == STATUS_CAPACITY && bytes.is_empty() {
                    (STATUS_FAILED, b"reply exceeds the size ceiling".to_vec())
                } else {
                    (status, bytes)
                }
            },
        )
    }

    fn call_growable_from(
        initial_capacity: usize,
        mut invoke: impl FnMut(&mut [u8]) -> (i32, usize),
    ) -> Result<Vec<u8>, RequireFailure> {
        let mut capacity = initial_capacity.max(fr_wire::outbound::INITIAL_REPLY_CAPACITY);
        loop {
            let mut buffer = vec![0_u8; capacity];
            let (status, written) = invoke(&mut buffer);
            if status == STATUS_CAPACITY {
                if capacity >= MAX_REPLY_CAPACITY {
                    return Err(RequireFailure::Capacity);
                }
                capacity = capacity.saturating_mul(2).min(MAX_REPLY_CAPACITY);
                continue;
            }
            buffer.truncate(written.min(buffer.len()));
            return if status == STATUS_OK {
                Ok(buffer)
            } else {
                Err(RequireFailure::Host(status, buffer))
            };
        }
    }

    fn call_require(
        &self,
        service: &str,
        method: u32,
        payload: &[u8],
        buffer: &mut [u8],
    ) -> (i32, usize) {
        let vtable = self.vtable.0;
        let mut written = 0_usize;
        // SAFETY: the copied vtable is live until this activation's
        // `teardown` returns; every buffer and name points to caller-owned
        // memory for the call's duration.
        let status = unsafe {
            (vtable.require)(
                vtable.host_handle,
                service.as_ptr(),
                service.len(),
                method,
                payload.as_ptr(),
                payload.len(),
                buffer.as_mut_ptr(),
                buffer.len(),
                &raw mut written,
            )
        };
        (status, written.min(buffer.len()))
    }

    /// Publishes one fire-and-forget event (enqueue-and-return) and returns
    /// the raw host status.
    #[must_use]
    pub fn emit(&self, event: &str, payload: &[u8]) -> i32 {
        let vtable = self.vtable.0;
        // SAFETY: the copied vtable is live until this activation's
        // `teardown` returns; both byte ranges are caller-owned and readable
        // for their stated lengths.
        unsafe {
            (vtable.emit)(
                vtable.host_handle,
                event.as_ptr(),
                event.len(),
                payload.as_ptr(),
                payload.len(),
            )
        }
    }

    /// Publishes one fire-and-forget event and maps a refusal status to a
    /// diagnostic.
    ///
    /// # Errors
    ///
    /// Returns the host refusal status.
    pub fn emit_checked(&self, event: &str, payload: &[u8]) -> Result<(), String> {
        let status = self.emit(event, payload);
        if status == STATUS_OK {
            Ok(())
        } else {
            Err(format!("emit {event} failed with host status {status}"))
        }
    }

    /// Grants `target_service`'s committed activation access to
    /// `granted_service` (the D31 registration primitive).
    ///
    /// # Errors
    ///
    /// Returns the host refusal status.
    pub fn grant(&self, target_service: &str, granted_service: &str) -> Result<(), String> {
        let vtable = self.vtable.0;
        // SAFETY: the copied vtable is live until this activation's
        // `teardown` returns; both names are read-only byte strings for the
        // call.
        let status = unsafe {
            (vtable.grant)(
                vtable.host_handle,
                target_service.as_ptr(),
                target_service.len(),
                granted_service.as_ptr(),
                granted_service.len(),
            )
        };
        if status == STATUS_OK {
            Ok(())
        } else {
            Err(format!(
                "grant {granted_service} to {target_service} failed with host status {status}"
            ))
        }
    }

    /// Registers one kernel teardown delivery: when this activation is
    /// disposed (including failed-setup rollback), the kernel calls `method`
    /// on `service` with `{"owner": <this activation>}`.
    ///
    /// # Errors
    ///
    /// Returns the host refusal status.
    pub fn watch(&self, service: &str, method: u32) -> Result<(), String> {
        let vtable = self.vtable.0;
        // SAFETY: the copied vtable is live until this activation's
        // `teardown` returns; the name buffer lives for the call.
        let status =
            unsafe { (vtable.watch)(vtable.host_handle, service.as_ptr(), service.len(), method) };
        if status == STATUS_OK {
            Ok(())
        } else {
            Err(format!(
                "watch {service}#{method} failed with host status {status}"
            ))
        }
    }

    /// Performs one synchronous five-mode kernel dispatch and returns the
    /// settled chain value (the identity continuation when untouched).
    ///
    /// # Errors
    ///
    /// Returns the host refusal status plus its reply detail, or the
    /// unified out-buffer ceiling text when the reply cannot fit.
    pub fn dispatch(&self, event: &str, mode: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let vtable = self.vtable.0;
        call_growable(|buffer| {
            let mut written = 0_usize;
            // SAFETY: same vtable lifetime and thread discipline as
            // `require`; buffers are caller-owned.
            let status = unsafe {
                (vtable.dispatch)(
                    vtable.host_handle,
                    event.as_ptr(),
                    event.len(),
                    mode,
                    payload.as_ptr(),
                    payload.len(),
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &raw mut written,
                )
            };
            (status, written.min(buffer.len()))
        })
        .map_err(|(status, bytes)| {
            if status == STATUS_CAPACITY && bytes.is_empty() {
                format!("dispatch {event}: reply still exceeds {MAX_REPLY_CAPACITY} bytes")
            } else {
                format!(
                    "outbound dispatch failed with host status {status}: {}",
                    String::from_utf8_lossy(&bytes)
                )
            }
        })
    }

    /// The inbound call's caller activation id, when one exists.
    #[must_use]
    pub fn caller_activation(&self) -> Option<u64> {
        let vtable = self.vtable.0;
        let mut buffer = [0_u8; 64];
        let mut written = 0_usize;
        // SAFETY: the copied vtable is live; the out buffer is
        // caller-owned.
        let status = unsafe {
            (vtable.caller_activation)(
                vtable.host_handle,
                buffer.as_mut_ptr(),
                buffer.len(),
                &raw mut written,
            )
        };
        if status != STATUS_OK {
            return None;
        }
        activation_id_from_json(&buffer[..written.min(buffer.len())])
    }

    /// Reads this activation's process-unique id, when the host exposes it.
    #[must_use]
    pub fn self_activation(&self) -> Option<u64> {
        let vtable = self.vtable.0;
        let mut buffer = [0_u8; 128];
        let mut written = 0_usize;
        // SAFETY: the self_activation entry is callable on every thread of
        // the plugin and follows the caller-owned buffer protocol.
        let status = unsafe {
            (vtable.self_activation)(
                vtable.host_handle,
                buffer.as_mut_ptr(),
                buffer.len(),
                &raw mut written,
            )
        };
        if status != STATUS_OK {
            return None;
        }
        activation_id_from_json(&buffer[..written.min(buffer.len())])
    }

    /// Read-only liveness probe (`Some(false)` only for a definite
    /// `STATUS_INACTIVE`; host errors stay conservative).
    #[must_use]
    pub fn activation_alive(&self, activation: u64) -> Option<bool> {
        let vtable = self.vtable.0;
        // SAFETY: the activation_alive entry is read-only and callable from
        // any thread.
        let status = unsafe { (vtable.activation_alive)(vtable.host_handle, activation) };
        if status == STATUS_OK {
            Some(true)
        } else if status == STATUS_INACTIVE {
            Some(false)
        } else {
            None
        }
    }
}

fn activation_id_from_json(bytes: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(bytes).ok()?;
    let key = "\"activation\"";
    let at = text.find(key)?;
    let rest = text[at + key.len()..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse::<u64>().ok()
    }
}

/// Reads one host-owned byte slice with the central null/zero edge rules.
///
/// # Safety
///
/// When `len > 0` and `ptr` is non-null, `ptr` must point to `len` readable
/// bytes valid for the lifetime of the returned slice (the host call's
/// borrowed buffer contract). A null pointer or zero length yields an empty
/// slice instead of undefined behavior.
#[must_use]
pub const unsafe fn read_host_slice<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if ptr.is_null() || len == 0 {
        return &[];
    }
    // SAFETY: the caller upholds the pointer/length contract above.
    unsafe { std::slice::from_raw_parts(ptr, len) }
}
