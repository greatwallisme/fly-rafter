//! Host-vtable scaffolding for tests that assemble `HostExports` by hand.
//!
//! The kernel fills every [`dougong_abi::HostExports`] entry on a real
//! activation. Test fixtures only pin the entries the code under test calls
//! and inherit the rest from [`inert_host_exports`] through struct-update
//! syntax:
//!
//! ```ignore
//! let host = HostExports { host_handle, require, ..fr_wire::vtable::inert_host_exports() };
//! ```
//!
//! Every [`inert_host_exports`] entry answers `STATUS_FAILED` without
//! touching its buffers, so a test that unexpectedly reaches an unpinned
//! entry fails deterministically instead of exercising a null function
//! pointer. The [`realm_stubs`] module is the deliberate exception: realm
//! entries carry no observable result a test asserts on, so those five
//! quiet entries (spawn / retire / require / the ABI v9 audit projection /
//! the ABI v10 call-right delegation) accept and one shared definition
//! replaces the former per-crate
//! `#[cfg(test)]` copies. That module name is the wire ABI term for a
//! fixed vtable entry, not unfinished work.

use std::os::raw::c_void;

use dougong_abi::{HostExports, STATUS_FAILED};

const extern "C" fn unused_require(
    _host: *mut c_void,
    _service: *const u8,
    _service_len: usize,
    _method: u32,
    _in_data: *const u8,
    _in_len: usize,
    _out_buf: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_FAILED
}

const extern "C" fn unused_emit(
    _host: *mut c_void,
    _event: *const u8,
    _event_len: usize,
    _payload: *const u8,
    _payload_len: usize,
) -> i32 {
    STATUS_FAILED
}

const extern "C" fn unused_grant(
    _host: *mut c_void,
    _target: *const u8,
    _target_len: usize,
    _granted: *const u8,
    _granted_len: usize,
) -> i32 {
    STATUS_FAILED
}

const extern "C" fn unused_dispatch(
    _host: *mut c_void,
    _event: *const u8,
    _event_len: usize,
    _mode: u32,
    _payload: *const u8,
    _payload_len: usize,
    _out_buf: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_FAILED
}

const extern "C" fn unused_realm_spawn(
    _host: *mut c_void,
    _realm: u64,
    _path: *const u8,
    _path_len: usize,
    _config: *const u8,
    _config_len: usize,
    _out_buf: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_FAILED
}

const extern "C" fn unused_realm_audit(
    _host: *mut c_void,
    _realm: u64,
    _out_buf: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_FAILED
}

const extern "C" fn unused_realm_retire(_host: *mut c_void, _child: u64) -> i32 {
    STATUS_FAILED
}

const extern "C" fn unused_realm_require(
    _host: *mut c_void,
    _realm: u64,
    _service: *const u8,
    _service_len: usize,
    _method: u32,
    _in_data: *const u8,
    _in_len: usize,
    _out_buf: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_FAILED
}

const extern "C" fn unused_realm_delegate(
    _host: *mut c_void,
    _realm: u64,
    _target: *const u8,
    _target_len: usize,
) -> i32 {
    STATUS_FAILED
}

const extern "C" fn unused_self_activation(
    _host: *mut c_void,
    _out_buf: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_FAILED
}

const extern "C" fn unused_caller_activation(
    _host: *mut c_void,
    _out_buf: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_FAILED
}

const extern "C" fn unused_watch(
    _host: *mut c_void,
    _service: *const u8,
    _service_len: usize,
    _method: u32,
) -> i32 {
    STATUS_FAILED
}

const extern "C" fn unused_activation_alive(_host: *mut c_void, _activation: u64) -> i32 {
    STATUS_FAILED
}

/// A `HostExports` whose every entry answers `STATUS_FAILED` and writes
/// nothing. Combine it with struct-update syntax to fill only the entries a
/// test actually drives.
#[must_use]
pub fn inert_host_exports() -> HostExports {
    HostExports {
        host_handle: std::ptr::null_mut(),
        require: unused_require,
        emit: unused_emit,
        grant: unused_grant,
        dispatch: unused_dispatch,
        realm_spawn: unused_realm_spawn,
        realm_retire: unused_realm_retire,
        realm_require: unused_realm_require,
        realm_audit: unused_realm_audit,
        realm_delegate: unused_realm_delegate,
        self_activation: unused_self_activation,
        caller_activation: unused_caller_activation,
        watch: unused_watch,
        activation_alive: unused_activation_alive,
    }
}

/// The ABI v6 realm-entry quiet entries for tests that never drive a realm
/// activation (D33).
///
/// All accept quietly. One definition replaces the per-crate
/// `#[cfg(test)]` copies; a test that unexpectedly needs a realm call still
/// surfaces through its own assertion, because these answer `STATUS_OK`
/// rather than failing at a null entry. Safe `extern "C"` functions coerce
/// to the `unsafe` table entries.
///
/// The `realm_stubs` name is the wire ABI term for these quiet
/// realm-entry vtable entries (D33), not unfinished work: tests that never
/// drive a realm activation install them wholesale.
pub mod realm_stubs {
    use std::os::raw::c_void;

    /// `realm_spawn`: the fixed D33 quiet arm (v9 config bytes accepted).
    pub const extern "C" fn spawn(
        _host: *mut c_void,
        _realm: u64,
        _path: *const u8,
        _path_len: usize,
        _config: *const u8,
        _config_len: usize,
        _out_buf: *mut u8,
        _cap: usize,
        _out_len: *mut usize,
    ) -> i32 {
        dougong_abi::STATUS_OK
    }

    /// `realm_retire`: accepts quietly.
    pub const extern "C" fn retire(_host: *mut c_void, _child: u64) -> i32 {
        dougong_abi::STATUS_OK
    }

    /// `realm_require`: accepts quietly.
    pub const extern "C" fn require(
        _host: *mut c_void,
        _realm: u64,
        _service: *const u8,
        _service_len: usize,
        _method: u32,
        _in_data: *const u8,
        _in_len: usize,
        _out_buf: *mut u8,
        _cap: usize,
        _out_len: *mut usize,
    ) -> i32 {
        dougong_abi::STATUS_OK
    }

    /// `realm_audit`: accepts quietly (the v9 service projection).
    pub const extern "C" fn audit(
        _host: *mut c_void,
        _realm: u64,
        _out_buf: *mut u8,
        _cap: usize,
        _out_len: *mut usize,
    ) -> i32 {
        dougong_abi::STATUS_OK
    }

    /// `realm_delegate`: accepts quietly (the v10 call-right delegation).
    pub const extern "C" fn delegate(
        _host: *mut c_void,
        _realm: u64,
        _target: *const u8,
        _target_len: usize,
    ) -> i32 {
        dougong_abi::STATUS_OK
    }
}
