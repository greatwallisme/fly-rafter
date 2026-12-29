//! The plan-mode prompt section registrations (`plan:policy` and
//! `plan:status`; dsh `PlanModeController`'s `systemPrompt.section` calls).

use std::sync::Mutex;

use dougong_abi::{HostExports, STATUS_OK, write_out};
use serde_json::{Value, json};

use super::HostLink;

struct Recorder {
    calls: Mutex<Vec<(String, u32, Value)>>,
}

unsafe extern "C" fn record_require(
    host: *mut std::ffi::c_void,
    service: *const u8,
    service_len: usize,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    // SAFETY: the handle is the leaked Recorder the test owns.
    let host = unsafe { &*host.cast::<Recorder>() };
    // SAFETY: service_len bytes readable per the host contract.
    let service = unsafe { fr_host_link::read_host_slice(service, service_len) };
    let service = std::str::from_utf8(service)
        .expect("service utf8")
        .to_owned();
    let payload: Value = if in_len == 0 || in_data.is_null() {
        Value::Null
    } else {
        // SAFETY: non-null and valid for in_len per the contract.
        let bytes = unsafe { fr_host_link::read_host_slice(in_data, in_len) };
        serde_json::from_slice(bytes).unwrap_or(Value::Null)
    };
    host.calls
        .lock()
        .expect("calls")
        .push((service, method, payload));
    // SAFETY: caller-owned buffer contract.
    if unsafe { write_out(b"{}", out, cap, out_len) } {
        STATUS_OK
    } else {
        dougong_abi::STATUS_CAPACITY
    }
}

#[test]
fn plan_sections_register_with_retirement_and_replacement() {
    let recorder: &'static Recorder = Box::leak(Box::new(Recorder {
        calls: Mutex::new(Vec::new()),
    }));
    let exports = HostExports {
        host_handle: std::ptr::from_ref(recorder)
            .cast_mut()
            .cast::<std::ffi::c_void>(),
        require: record_require,
        ..fr_wire::vtable::inert_host_exports()
    };
    let link = HostLink::new(exports);
    super::activation::register_plan_policy_section(&link).expect("the plan sections register");
    let calls = recorder.calls.lock().expect("calls").clone();
    assert_eq!(calls.len(), 2, "{calls:?}");
    let policy = &calls[0].2;
    assert_eq!(policy["name"], json!("plan:policy"));
    assert_eq!(policy["order"], json!(500.0));
    assert_eq!(
        policy["retirement"],
        json!(crate::plan_mode::POLICY_SECTION_RETIREMENT)
    );
    assert_eq!(
        policy["text"]["textProvider"]["service"],
        json!(crate::service::SERVICE_NAME)
    );
    assert_eq!(
        policy["text"]["textProvider"]["method"],
        json!(crate::service::METHOD_PLAN_POLICY_SECTION)
    );
    let status = &calls[1].2;
    assert_eq!(status["name"], json!("plan:status"));
    assert_eq!(status["order"], json!(501.0));
    assert_eq!(
        status["retirement"],
        json!(crate::plan_mode::STATUS_SECTION_RETIREMENT)
    );
    assert_eq!(status["replacement"], json!(""));
    assert_eq!(
        status["text"]["textProvider"]["method"],
        json!(crate::service::METHOD_PLAN_STATUS_SECTION)
    );
}

#[test]
fn sidechat_section_registers_with_order_retirement_and_dynamic_providers() {
    let recorder: &'static Recorder = Box::leak(Box::new(Recorder {
        calls: Mutex::new(Vec::new()),
    }));
    let exports = HostExports {
        host_handle: std::ptr::from_ref(recorder)
            .cast_mut()
            .cast::<std::ffi::c_void>(),
        require: record_require,
        ..fr_wire::vtable::inert_host_exports()
    };
    let link = HostLink::new(exports);
    super::activation::register_sidechat_policy_section(&link)
        .expect("the sidechat section registers");
    let calls = recorder.calls.lock().expect("calls").clone();
    assert_eq!(calls.len(), 1, "{calls:?}");
    let section = &calls[0].2;
    assert_eq!(section["name"], json!("sidechat:policy"));
    assert_eq!(section["order"], json!(502.0));
    assert_eq!(
        section["retirement"],
        json!(crate::service::RETIREMENT_TEXT)
    );
    assert_eq!(
        section["replacement"]["textProvider"]["method"],
        json!(crate::service::METHOD_SIDECHAT_REPLACEMENT_SECTION)
    );
    assert_eq!(
        section["text"]["textProvider"]["method"],
        json!(crate::service::METHOD_SIDECHAT_POLICY_SECTION)
    );
}

/// A plan controller over inert seams (the session-event tests only need
/// the `agent-preset/selected` offer edge to be a no-op).
pub(super) fn plan_controller() -> crate::plan_controller::PlanController {
    #[derive(Debug)]
    struct InertSeams;
    impl crate::plan_controller::PlanSeams for InertSeams {
        fn projection_state(&self, _session: &str, _key: &str) -> Result<Option<Value>, String> {
            Ok(None)
        }
        fn append_plan_mode(&self, _session: &str, _active: bool) -> Result<(), String> {
            Ok(())
        }
        fn inject(&self, _session: &str, _message: Value) -> Result<(), String> {
            Ok(())
        }
        fn set_agent_tools(&self, _agent: &str, _names: &[String]) -> Result<(), String> {
            Ok(())
        }
        fn list_agents(&self) -> Result<Vec<String>, String> {
            Ok(Vec::new())
        }
    }
    crate::plan_controller::PlanController::new(Box::new(InertSeams))
}

#[test]
fn plan_mode_boundary_flush_serves_without_pending_selection() {
    let host: &'static super::tests::SetupHost = Box::leak(Box::new(super::tests::SetupHost {
        watches: std::sync::Mutex::new(Vec::new()),
        requires: std::sync::Mutex::new(Vec::new()),
        fail_method: std::sync::Mutex::new(None),
        replies: std::sync::Mutex::new(std::collections::BTreeMap::new()),
    }));
    let Some(state) = super::BuiltinState::try_new(Some(super::tests::setup_link(host))) else {
        panic!("the setup must succeed");
    };
    let reply = super::serve_plan_mode(
        &state,
        fr_wire::services::plan_mode::METHOD_PRE_STEP_BOUNDARY,
        br#"{"agent":"s1"}"#,
    )
    .expect("the boundary flush serves");
    let parsed: Value = serde_json::from_slice(&reply).expect("json");
    assert_eq!(parsed["message"], Value::Null);
    let raw = Box::into_raw(Box::new(state)).cast::<std::ffi::c_void>();
    // SAFETY: the raw handle came from `try_new` and is torn down once.
    unsafe { super::teardown(raw) };
}
