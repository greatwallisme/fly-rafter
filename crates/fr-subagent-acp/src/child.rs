// Rust guideline compliant 2026-11-10
//! The child-process transport the engine drives: the `subprocess`
//! service over a wire link in production, a scripted double in tests.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};

/// The synchronous require/emit face the bridge consumes (the copied
/// outbound vtable in production).
pub trait WireLink: Send + Sync {
    /// One synchronous require round trip.
    ///
    /// # Errors
    ///
    /// The transport refusal text.
    fn require(&self, service: &str, method: u32, body: &Value) -> Result<Value, String>;
}

/// One slice read of the child's stdout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildRead {
    /// New text from the requested offset.
    pub text: String,
    /// The next whole-stream offset.
    pub next_offset: u64,
    /// The stream sealed (the child exited).
    pub sealed: bool,
}

/// The child-process operations the engine uses.
pub trait Child: Send + Sync {
    /// Writes one UTF-8 chunk to the child's stdin.
    ///
    /// # Errors
    ///
    /// The pipe refusal (closed or child gone).
    fn write(&self, text: &str) -> Result<(), String>;
    /// One bounded stdout slice read.
    ///
    /// # Errors
    ///
    /// The stream read refusal.
    fn read(&self, from: u64, timeout_ms: f64) -> Result<ChildRead, String>;
    /// Closes the child's stdin (EOF), a no-op when already closed.
    fn close_stdin(&self);
    /// Waits up to the timeout for the child's managed range to exit.
    fn wait_exit(&self, timeout_ms: f64) -> bool;
    /// Begins the managed-range termination (idempotent).
    fn terminate(&self);
}

/// The `subprocess`-backed child.
pub struct SubprocessChild {
    link: Arc<dyn WireLink>,
    handle: String,
}

impl std::fmt::Debug for SubprocessChild {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SubprocessChild")
            .field("handle", &self.handle)
            .finish_non_exhaustive()
    }
}

impl SubprocessChild {
    /// Spawns one child ACP agent process through the subprocess service
    /// (streamed stdin, collected stdout, inherited stderr).
    ///
    /// # Errors
    ///
    /// The spawn refusal or a malformed reply.
    pub fn spawn(
        link: Arc<dyn WireLink>,
        command: &str,
        args: &[String],
        cwd: &str,
        env: &HashMap<String, String>,
        grace_ms: f64,
    ) -> Result<Self, String> {
        let mut program = Vec::with_capacity(args.len() + 1);
        program.push(command.to_owned());
        program.extend(args.iter().cloned());
        let env: HashMap<String, Option<String>> = env
            .iter()
            .map(|(name, value)| (name.clone(), Some(value.clone())))
            .collect();
        let reply = link.require(
            fr_wire::services::subprocess::SERVICE_NAME,
            fr_wire::services::subprocess::METHOD_SPAWN,
            &json!({
                "argv": program,
                "cwd": cwd,
                "stdio": {
                    "stdin": { "stream": true },
                    "stdout": { "max_bytes": 4 * 1024 * 1024 },
                    "stderr": "inherit",
                },
                "grace_ms": grace_ms,
                "env": env,
            }),
        )?;
        let handle = reply
            .get("handle")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "subprocess spawn reply lacks handle".to_owned())?;
        Ok(Self { link, handle })
    }
}

impl Child for SubprocessChild {
    fn write(&self, text: &str) -> Result<(), String> {
        self.link
            .require(
                fr_wire::services::subprocess::SERVICE_NAME,
                fr_wire::services::subprocess::METHOD_WRITE,
                &json!({ "handle": self.handle, "data": text }),
            )
            .map(|_| ())
    }

    fn read(&self, from: u64, timeout_ms: f64) -> Result<ChildRead, String> {
        let reply = self.link.require(
            fr_wire::services::subprocess::SERVICE_NAME,
            fr_wire::services::subprocess::METHOD_WAIT_OUTPUT,
            &json!({
                "handle": self.handle,
                "stream": "stdout",
                "from": from,
                "timeout_ms": timeout_ms,
            }),
        )?;
        let read = reply.get("read").cloned().unwrap_or(Value::Null);
        Ok(ChildRead {
            text: read
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            next_offset: read
                .get("next_offset")
                .and_then(Value::as_u64)
                .unwrap_or(from),
            sealed: reply
                .get("sealed")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }

    fn close_stdin(&self) {
        let _ = self.link.require(
            fr_wire::services::subprocess::SERVICE_NAME,
            fr_wire::services::subprocess::METHOD_CLOSE_STDIN,
            &json!({ "handle": self.handle }),
        );
    }

    fn wait_exit(&self, timeout_ms: f64) -> bool {
        self.link
            .require(
                fr_wire::services::subprocess::SERVICE_NAME,
                fr_wire::services::subprocess::METHOD_WAIT,
                &json!({ "handle": self.handle, "timeout_ms": timeout_ms }),
            )
            .ok()
            .and_then(|reply| reply.get("settled").and_then(Value::as_bool))
            .unwrap_or(false)
    }

    fn terminate(&self) {
        let _ = self.link.require(
            fr_wire::services::subprocess::SERVICE_NAME,
            fr_wire::services::subprocess::METHOD_TERMINATE,
            &json!({ "handle": self.handle }),
        );
        // The dispose ladder is this bridge's last touch of the handle:
        // retire the row so a long delegating session keeps no settled
        // process entries.
        let _ = self.link.require(
            fr_wire::services::subprocess::SERVICE_NAME,
            fr_wire::services::subprocess::METHOD_DISPOSE,
            &json!({ "handle": self.handle }),
        );
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;

    use serde_json::{Value, json};

    use super::{Child, SubprocessChild, WireLink};

    /// One scripted link: spawn answers a handle, the slice wait answers
    /// a fixed read with its wire offset.
    struct ScriptedLink;

    impl WireLink for ScriptedLink {
        fn require(&self, _service: &str, method: u32, _body: &Value) -> Result<Value, String> {
            if method == fr_wire::services::subprocess::METHOD_WAIT_OUTPUT {
                return Ok(json!({
                    "read": { "text": "frame\n", "next_offset": 42, "lossy": false },
                    "sealed": false,
                }));
            }
            Ok(json!({ "handle": "scripted-handle" }))
        }
    }

    #[test]
    fn the_slice_wait_advances_on_the_wire_offset() {
        let child = SubprocessChild::spawn(
            Arc::new(ScriptedLink),
            "agent",
            &[],
            "/",
            &HashMap::new(),
            1_000.0,
        )
        .expect("the scripted spawn answers a handle");
        let read = child.read(0, 100.0).expect("the scripted read answers");
        assert_eq!(read.text, "frame\n");
        assert_eq!(
            read.next_offset, 42,
            "the wire offset field advances the cursor"
        );
        assert!(!read.sealed);
    }
}
