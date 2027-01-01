//! Unit tests for the answerer activation descriptor, registration chain,
//! and begin/poll/cancel wait loop.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::logic::{self, Registrations};
use crate::seam::Seam;
use crate::shell;
use crate::wire::{DESCRIPTOR, PLUGIN_NAME, PROVIDED_SERVICE};

/// The scripted handler shape.
type Handler = Box<dyn Fn(&str, u32, &Value) -> Result<Value, String> + Send + Sync>;

/// A scripted seam recording every call.
struct ScriptedSeam {
    calls: Mutex<Vec<(String, u32, Value)>>,
    grants: Mutex<Vec<(String, String)>>,
    alive: Arc<AtomicBool>,
    handler: Handler,
}

impl ScriptedSeam {
    fn new(
        handler: impl Fn(&str, u32, &Value) -> Result<Value, String> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Self::with_alive(handler, Arc::new(AtomicBool::new(true)))
    }

    fn with_alive(
        handler: impl Fn(&str, u32, &Value) -> Result<Value, String> + Send + Sync + 'static,
        alive: Arc<AtomicBool>,
    ) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            grants: Mutex::new(Vec::new()),
            alive,
            handler: Box::new(handler),
        })
    }

    fn calls(&self) -> Vec<(String, u32, Value)> {
        self.calls.lock().expect("calls lock").clone()
    }

    fn grants(&self) -> Vec<(String, String)> {
        self.grants.lock().expect("grants lock").clone()
    }
}

impl std::fmt::Debug for ScriptedSeam {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptedSeam").finish_non_exhaustive()
    }
}

impl Seam for ScriptedSeam {
    fn require(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
        self.calls
            .lock()
            .expect("calls lock")
            .push((service.to_owned(), method, payload.clone()));
        (self.handler)(service, method, payload)
    }

    fn grant(&self, target: &str, granted: &str) -> Result<(), String> {
        self.grants
            .lock()
            .expect("grants lock")
            .push((target.to_owned(), granted.to_owned()));
        Ok(())
    }

    fn activation_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }
}

#[test]
fn descriptor_provides_sdk_answerer_and_injects_the_four_services() {
    let parsed: Value = serde_json::from_slice(DESCRIPTOR).expect("descriptor json");
    assert_eq!(parsed["name"], json!(PLUGIN_NAME));
    assert_eq!(parsed["provide"], json!([PROVIDED_SERVICE]));
    assert_eq!(
        parsed["inject"],
        json!(["sdk-startup", "tools", "approval", "user-questions"])
    );
    assert_eq!(parsed["listen"], json!({}));
}

#[test]
fn registration_grants_and_installs_endpoints_then_teardown_unregisters() {
    let seam = ScriptedSeam::new(|_service, method, _payload| {
        Ok(match method {
            4 => json!({ "token": 7 }),    // approval register
            1202 => json!({ "token": 9 }), // user-questions register
            _ => json!({}),
        })
    });
    let raw = Box::into_raw(Box::new(shell::ShellState::new(Box::new(Arc::clone(
        &seam,
    )))))
    .cast::<std::ffi::c_void>();
    // SAFETY: the raw state comes from Box::into_raw and is torn down once.
    unsafe { shell::teardown(raw) };
    let grants = seam.grants();
    assert_eq!(
        grants,
        vec![
            ("approval".to_owned(), "sdk-answerer".to_owned()),
            ("user-questions".to_owned(), "sdk-answerer".to_owned()),
        ]
    );
    let calls = seam.calls();
    let approval_register = calls
        .iter()
        .find(|(service, method, _)| {
            service == fr_wire::services::approval::SERVICE_NAME
                && *method == fr_wire::services::approval::METHOD_REGISTER_ANSWERER
        })
        .expect("approval registration");
    assert_eq!(
        approval_register.2,
        json!({
            "endpoint": {
                "service": "sdk-answerer",
                "method": fr_wire::sdk::ANSWERER_METHOD_APPROVAL
            }
        })
    );
    let question_register = calls
        .iter()
        .find(|(service, method, _)| {
            service == fr_wire::services::user_questions::SERVICE_NAME
                && *method == fr_wire::services::user_questions::METHOD_REGISTER_ANSWERER
        })
        .expect("question registration");
    assert_eq!(
        question_register.2,
        json!({
            "endpoint": {
                "service": "sdk-answerer",
                "method": fr_wire::sdk::ANSWERER_METHOD_QUESTION
            }
        })
    );
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::approval::SERVICE_NAME
            && *method == fr_wire::services::approval::METHOD_UNREGISTER_ANSWERER
            && payload == &json!({ "token": 7 })
    }));
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::user_questions::SERVICE_NAME
            && *method == fr_wire::services::user_questions::METHOD_UNREGISTER_ANSWERER
            && payload == &json!({ "token": 9 })
    }));
}

#[test]
fn failed_second_registration_rolls_back_the_first() {
    let seam = ScriptedSeam::new(|_service, method, _payload| match method {
        4 => Ok(json!({ "token": 7 })),
        1202 => Err("question provider refused".to_owned()),
        _ => Ok(json!({})),
    });
    let registrations = logic::register(seam.as_ref());
    assert_eq!(registrations, Registrations::default());
    let calls = seam.calls();
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::services::approval::SERVICE_NAME
            && *method == fr_wire::services::approval::METHOD_UNREGISTER_ANSWERER
            && payload == &json!({ "token": 7 })
    }));
}

#[test]
fn answer_returns_immediate_replies_and_polls_pending_requests() {
    let seam = ScriptedSeam::new(|service, method, _payload| {
        assert_eq!(service, fr_wire::sdk::STARTUP_SERVICE);
        Ok(match method {
            m if m == fr_wire::sdk::STARTUP_METHOD_ANSWER_BEGIN => {
                json!({ "reply": { "delegate": true } })
            }
            _ => json!({}),
        })
    });
    let reply = logic::answer(
        seam.as_ref(),
        fr_wire::sdk::ANSWER_KIND_QUESTION,
        &json!({ "questions": [] }),
    )
    .expect("immediate");
    assert_eq!(reply, json!({ "delegate": true }));

    let polls = Arc::new(Mutex::new(0_u32));
    let polls_sink = Arc::clone(&polls);
    let pending = ScriptedSeam::new(move |service, method, payload| {
        if service == fr_wire::services::tools::SERVICE_NAME
            && method == fr_wire::services::tools::METHOD_ABORT_STATE
        {
            assert_eq!(payload["token"], json!(42));
            return Ok(json!({ "aborted": false }));
        }
        assert_eq!(service, fr_wire::sdk::STARTUP_SERVICE);
        match method {
            m if m == fr_wire::sdk::STARTUP_METHOD_ANSWER_BEGIN => Ok(json!({
                "pending": 11,
                "token": 42,
            })),
            m if m == fr_wire::sdk::STARTUP_METHOD_ANSWER_POLL => {
                assert_eq!(payload["requestId"], json!(11));
                let mut count = polls_sink.lock().expect("polls lock");
                *count += 1;
                if *count == 1 {
                    Ok(json!({ "pending": true }))
                } else {
                    Ok(json!({ "reply": { "answer": "allowed-once" } }))
                }
            }
            _ => Ok(json!({})),
        }
    });
    let reply = logic::answer(
        pending.as_ref(),
        fr_wire::sdk::ANSWER_KIND_APPROVAL,
        &json!({ "agent": "s", "tool_name": "bash", "token": 42 }),
    )
    .expect("polled");
    assert_eq!(reply, json!({ "answer": "allowed-once" }));
    let calls = pending.calls();
    assert!(
        calls.iter().any(|(_, method, payload)| *method
            == fr_wire::services::tools::METHOD_ABORT_STATE
            && payload["token"] == json!(42)),
        "the pending loop polls the asking tool's abort state"
    );
}

#[test]
fn tool_abort_cancels_a_pending_request_with_the_tool_cause() {
    let seam = ScriptedSeam::new(|service, method, payload| {
        if service == fr_wire::services::tools::SERVICE_NAME
            && method == fr_wire::services::tools::METHOD_ABORT_STATE
        {
            return Ok(json!({ "aborted": true }));
        }
        assert_eq!(service, fr_wire::sdk::STARTUP_SERVICE);
        Ok(match method {
            m if m == fr_wire::sdk::STARTUP_METHOD_ANSWER_BEGIN => {
                json!({ "pending": 5, "token": 77 })
            }
            m if m == fr_wire::sdk::STARTUP_METHOD_ANSWER_CANCEL => {
                assert_eq!(payload["cause"], json!(fr_wire::sdk::CANCEL_CAUSE_TOOL));
                json!({})
            }
            m if m == fr_wire::sdk::STARTUP_METHOD_ANSWER_POLL => {
                json!({ "reply": { "answer": "cancelled" } })
            }
            _ => json!({}),
        })
    });
    let reply = logic::answer(
        seam.as_ref(),
        fr_wire::sdk::ANSWER_KIND_APPROVAL,
        &json!({ "agent": "s", "tool_name": "bash", "token": 77 }),
    )
    .expect("cancelled");
    assert_eq!(reply, json!({ "answer": "cancelled" }));
    let calls = seam.calls();
    let position = |method: u32| {
        calls
            .iter()
            .position(|(service, seen, _)| {
                service == fr_wire::sdk::STARTUP_SERVICE && *seen == method
            })
            .unwrap_or_else(|| panic!("missing startup method {method}: {calls:?}"))
    };
    assert!(
        position(fr_wire::sdk::STARTUP_METHOD_ANSWER_CANCEL)
            < position(fr_wire::sdk::STARTUP_METHOD_ANSWER_POLL),
        "the tool abort cancels before the settling poll"
    );
}

#[test]
fn dead_activation_cancels_with_shutdown_and_fails_closed() {
    let seam = ScriptedSeam::new(|_service, method, _payload| match method {
        m if m == fr_wire::sdk::STARTUP_METHOD_ANSWER_BEGIN => {
            Ok(json!({ "pending": 3, "token": 9 }))
        }
        m if m == fr_wire::sdk::STARTUP_METHOD_ANSWER_CANCEL => Ok(json!({})),
        m if m == fr_wire::sdk::STARTUP_METHOD_ANSWER_POLL => {
            Err("SDK server is not running".to_owned())
        }
        _ => Ok(json!({})),
    });
    seam.alive.store(false, Ordering::Release);
    let reply = logic::answer(
        seam.as_ref(),
        fr_wire::sdk::ANSWER_KIND_QUESTION,
        &json!({ "agent": "s", "questions": [{"id": "q", "question": "Q?"}] }),
    )
    .expect("fallback");
    assert_eq!(reply["error"]["code"], json!("ASK_ABORTED"));
    let calls = seam.calls();
    assert!(calls.iter().any(|(service, method, payload)| {
        service == fr_wire::sdk::STARTUP_SERVICE
            && *method == fr_wire::sdk::STARTUP_METHOD_ANSWER_CANCEL
            && payload["cause"] == json!(fr_wire::sdk::CANCEL_CAUSE_SHUTDOWN)
    }));
}

#[test]
fn activation_death_keeps_an_already_sent_tool_abort_cancel() {
    let alive = Arc::new(AtomicBool::new(true));
    let alive_sink = Arc::clone(&alive);
    let polls = Arc::new(Mutex::new(0_u8));
    let polls_sink = Arc::clone(&polls);
    let seam = ScriptedSeam::with_alive(
        move |service, method, _payload| {
            if service == fr_wire::services::tools::SERVICE_NAME
                && method == fr_wire::services::tools::METHOD_ABORT_STATE
            {
                alive_sink.store(false, Ordering::Release);
                return Ok(json!({ "aborted": true }));
            }
            assert_eq!(service, fr_wire::sdk::STARTUP_SERVICE);
            match method {
                m if m == fr_wire::sdk::STARTUP_METHOD_ANSWER_BEGIN => {
                    Ok(json!({ "pending": 1, "token": 5 }))
                }
                m if m == fr_wire::sdk::STARTUP_METHOD_ANSWER_CANCEL => Ok(json!({})),
                m if m == fr_wire::sdk::STARTUP_METHOD_ANSWER_POLL => {
                    let mut count = polls_sink.lock().expect("polls lock");
                    *count += 1;
                    if *count == 1 {
                        Ok(json!({}))
                    } else {
                        Err("server gone".to_owned())
                    }
                }
                _ => Ok(json!({})),
            }
        },
        alive,
    );
    let reply = logic::answer(
        seam.as_ref(),
        fr_wire::sdk::ANSWER_KIND_APPROVAL,
        &json!({ "agent": "s" }),
    )
    .expect("fallback reply");
    assert_eq!(reply, json!({ "answer": "cancelled" }));
    let cancels: Vec<Value> = seam
        .calls()
        .into_iter()
        .filter(|(service, method, _)| {
            service == fr_wire::sdk::STARTUP_SERVICE
                && *method == fr_wire::sdk::STARTUP_METHOD_ANSWER_CANCEL
        })
        .map(|(_, _, payload)| payload)
        .collect();
    assert_eq!(
        cancels.len(),
        1,
        "no second shutdown cancel overwrites the tool cause"
    );
    assert_eq!(cancels[0]["cause"], json!(fr_wire::sdk::CANCEL_CAUSE_TOOL));
}
