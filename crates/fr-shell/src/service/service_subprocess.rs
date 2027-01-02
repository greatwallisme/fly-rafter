use super::{
    ShellService, SubprocessEntry, WireSpawnSpec, ms_checked, outcome_message, require_str,
    stream_request,
};
use crate::remote::RemoteSubprocess;
use crate::subprocess::{PipeChannel, SubprocessHandle};
use serde_json::Value;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

/// The two raw child pipes one spawn can stream (`readStream`).
enum PipeReader {
    Stdout(std::process::ChildStdout),
    Stderr(std::process::ChildStderr),
}

impl PipeReader {
    /// Spawns the bounded pipe channel over the taken raw pipe.
    fn spawn(pipe: Self, label: &str) -> Result<Arc<PipeChannel>, String> {
        match pipe {
            Self::Stdout(reader) => PipeChannel::spawn(reader, label),
            Self::Stderr(reader) => PipeChannel::spawn(reader, label),
        }
    }
}

impl ShellService {
    /// Serves the `'subprocess'` low band.
    pub(super) fn serve_subprocess(&self, method: u32, request: &Value) -> Result<Value, String> {
        if method != 0
            && let Some(remote) = &self.remote
        {
            return self.serve_remote_subprocess(remote, method, request);
        }
        match method {
            0 => Ok(json!({
                "plugin": crate::plugin_shell::PLUGIN_NAME,
                "service": "subprocess",
                "methods": ["describe", "spawn", "read", "wait", "terminate", "resolveExecutable", "write", "closeStdin", "waitOutput", "dispose", "readStream"],
            })),
            1 => {
                let mut spec: WireSpawnSpec = serde_json::from_value(request.clone())
                    .map_err(|error| format!("subprocess spawn payload decode failed: {error}"))?;
                let tool_call = spec.tool_call.take();
                let handle = crate::subprocess::spawn(&spec.into_domain(), None)?;
                let id = uuid::Uuid::new_v4().simple().to_string();
                let entry = SubprocessEntry {
                    handle: Arc::new(handle),
                    tool_call,
                    pipes: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
                };
                self.subprocesses
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(id.clone(), entry);
                Ok(json!({ "handle": id }))
            }
            2 => {
                let (handle, stream, from) = stream_request(request)?;
                let entry = self.subprocess_handle(&handle)?;
                let read = match stream.as_str() {
                    "stdout" => entry
                        .stdout_collector()
                        .ok_or_else(|| format!("handle {handle} has no collected stdout stream"))?
                        .read_from(from),
                    "stderr" => entry
                        .stderr_collector()
                        .ok_or_else(|| format!("handle {handle} has no collected stderr stream"))?
                        .read_from(from),
                    other => return Err(format!("unknown subprocess stream {other}")),
                };
                serde_json::to_value(read)
                    .map_err(|error| format!("subprocess read reply encode failed: {error}"))
            }
            3 => {
                let handle = require_str(request, "handle", "subprocess wait")?;
                let timeout_ms = request
                    .get("timeout_ms")
                    .and_then(Value::as_f64)
                    .ok_or_else(|| "subprocess wait payload requires timeout_ms".to_owned())?;
                let timeout_ms = ms_checked(timeout_ms, "invalid wait timeout")?;
                let entry = self.subprocess_handle(&handle)?;
                let settled =
                    entry.wait_for_exit(Some(Instant::now() + Duration::from_millis(timeout_ms)));
                if !settled {
                    return Ok(json!({ "settled": false }));
                }
                Ok(outcome_message(
                    entry.settled_outcome(),
                    entry.kill_reason(),
                ))
            }
            4 => {
                let handle = require_str(request, "handle", "subprocess terminate")?;
                let entry = self.subprocess_handle(&handle)?;
                entry.terminate();
                Ok(json!({}))
            }
            5 => {
                let command = require_str(request, "command", "subprocess resolveExecutable")?;
                let path = crate::subprocess::resolve_executable(&command)?;
                Ok(json!({ "path": path }))
            }
            6 => {
                let handle = require_str(request, "handle", "subprocess write")?;
                let data = require_str(request, "data", "subprocess write")?;
                let entry = self.subprocess_handle(&handle)?;
                entry.write_stdin(data.as_bytes())?;
                Ok(json!({}))
            }
            7 => {
                let handle = require_str(request, "handle", "subprocess closeStdin")?;
                let entry = self.subprocess_handle(&handle)?;
                entry.close_stdin();
                Ok(json!({}))
            }
            8 => self.wait_output(request),
            11 => self.read_stream(request),
            9 => {
                let handle = require_str(request, "handle", "subprocess dispose")?;
                self.retire_subprocess(&handle);
                Ok(json!({}))
            }
            other => Err(format!("unknown subprocess method {other}")),
        }
    }
    /// Forwards one `'subprocess'` operation to the granted
    /// `'subprocess-ssh'` provider face (the fr structural carrier for dsh
    /// subprocess-ssh's remote ctx.subprocess).
    pub(super) fn serve_remote_subprocess(
        &self,
        remote: &Arc<dyn RemoteSubprocess>,
        method: u32,
        request: &Value,
    ) -> Result<Value, String> {
        match method {
            1 => {
                let tool_call = match request.get("tool_call") {
                    None | Some(Value::Null) => None,
                    Some(value) => {
                        Some(serde_json::from_value(value.clone()).map_err(|error| {
                            format!("subprocess spawn tool_call decode: {error}")
                        })?)
                    }
                };
                let reply = remote.call(1, request)?;
                let handle = reply
                    .get("handle")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "subprocess-ssh spawn reply requires handle".to_owned())?
                    .to_owned();
                self.remote_subprocesses
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(handle, tool_call);
                Ok(reply)
            }
            2..=8 | 10 | 11 => remote.call(method, request),
            9 => {
                let handle = require_str(request, "handle", "subprocess dispose")?;
                self.remote_subprocesses
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(&handle);
                remote.call(method, request)
            }
            other => Err(format!("unknown subprocess method {other}")),
        }
    }
    /// One bounded slice wait over a collected stream (the M3 ACP
    /// client's line pump): parks until data arrives or the stream seals.
    /// An optional positive `max_bytes` caps this reply's raw slice so a
    /// large listing can page under the host reply ceiling.
    pub(super) fn wait_output(&self, request: &Value) -> Result<Value, String> {
        let handle = require_str(request, "handle", "subprocess waitOutput")?;
        let stream = require_str(request, "stream", "subprocess waitOutput")?;
        let from = request.get("from").and_then(Value::as_u64).unwrap_or(0);
        let max_bytes = match request.get("max_bytes") {
            None | Some(Value::Null) => usize::MAX,
            Some(value) => {
                let raw = value.as_u64().filter(|raw| *raw > 0).ok_or_else(|| {
                    "subprocess waitOutput max_bytes must be a positive integer".to_owned()
                })?;
                usize::try_from(raw).unwrap_or(usize::MAX)
            }
        };
        let timeout_ms = request
            .get("timeout_ms")
            .and_then(Value::as_f64)
            .ok_or_else(|| "subprocess waitOutput payload requires timeout_ms".to_owned())?;
        let timeout_ms = ms_checked(timeout_ms, "invalid waitOutput timeout")?;
        let wait_from = request
            .get("wait_from")
            .and_then(Value::as_u64)
            .unwrap_or(from);
        let entry = self.subprocess_handle(&handle)?;
        let collector = match stream.as_str() {
            "stdout" => entry.stdout_collector().cloned(),
            "stderr" => entry.stderr_collector().cloned(),
            other => return Err(format!("unknown subprocess stream {other}")),
        }
        .ok_or_else(|| format!("handle {handle} has no collected {stream} stream"))?;
        let _data = collector.wait_for_growth(wait_from, Duration::from_millis(timeout_ms));
        let read = collector.read_from_bounded(from, max_bytes);
        Ok(json!({ "read": read, "sealed": collector.is_sealed() }))
    }
    /// One bounded raw read from a streamed (`pipe`) output disposition (the
    /// dsh `'pipe'` stdout consumer): takes the raw pipe on first use, spawns
    /// the bounded reader, and waits up to `timeout_ms` for the next chunk.
    /// Answers `{data: base64, eof}`.
    pub(super) fn read_stream(&self, request: &Value) -> Result<Value, String> {
        let handle = require_str(request, "handle", "subprocess readStream")?;
        let stream = require_str(request, "stream", "subprocess readStream")?;
        if stream != "stdout" && stream != "stderr" {
            return Err(format!("unknown subprocess stream {stream}"));
        }
        let timeout_ms = request
            .get("timeout_ms")
            .and_then(Value::as_f64)
            .ok_or_else(|| "subprocess readStream payload requires timeout_ms".to_owned())?;
        let timeout_ms = ms_checked(timeout_ms, "invalid readStream timeout")?;
        let (entry_handle, entry_pipes) = {
            let table = self
                .subprocesses
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let entry = table
                .get(&handle)
                .ok_or_else(|| format!("unknown subprocess handle {handle}"))?;
            let borrowed = (Arc::clone(&entry.handle), Arc::clone(&entry.pipes));
            drop(table);
            borrowed
        };
        let channel = {
            let mut pipes = entry_pipes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(channel) = pipes.get(&stream) {
                Arc::clone(channel)
            } else {
                let pipe = match stream.as_str() {
                    "stdout" => entry_handle.take_stdout_pipe().map(PipeReader::Stdout),
                    _ => entry_handle.take_stderr_pipe().map(PipeReader::Stderr),
                }
                .ok_or_else(|| format!("handle {handle} has no streamed {stream} stream"))?;
                let channel = PipeReader::spawn(pipe, &stream)?;
                pipes.insert(stream, Arc::clone(&channel));
                channel
            }
        };
        let chunk = channel.read_chunk(Duration::from_millis(timeout_ms));
        Ok(json!({
            "data": fr_wire::base64::encode_base64(&chunk.data),
            "eof": chunk.eof,
        }))
    }

    /// Retires one subprocess row whose owner is done with it (the dsh
    /// `live.delete` after `waitForExit`): the collected streams stay
    /// readable until this call, because the consumer owns the handle
    /// for as long as it may still read them.
    pub(super) fn retire_subprocess(&self, handle: &str) {
        let removed = self
            .subprocesses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(handle);
        if let Some(entry) = removed {
            for channel in entry
                .pipes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .values()
            {
                channel.close();
            }
        }
    }
    /// Looks up one live subprocess handle by id (the low-band arms'
    /// shared unknown-handle refusal).
    pub(super) fn subprocess_handle(
        &self,
        handle: &str,
    ) -> Result<Arc<crate::subprocess::SubprocessHandle>, String> {
        let table = self
            .subprocesses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        table
            .get(handle)
            .map(|entry| Arc::clone(&entry.handle))
            .ok_or_else(|| format!("unknown subprocess handle {handle}"))
    }
    /// Terminates every subprocess bound to one tool call, recording the
    /// kill cause first so the waiting body reads the cause from the
    /// wait reply (the Q16b-3A carrier leg; the count of killed handles
    /// rides back).
    pub(super) fn sweep_subprocesses_by_tool_call(
        &self,
        call_id: &str,
        reason: Option<&str>,
    ) -> usize {
        let prefix = format!("{call_id}:ptc:");
        if let Some(remote) = &self.remote {
            let matched: Vec<String> = self
                .remote_subprocesses
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .filter(|(_, tool_call)| {
                    tool_call.as_ref().is_some_and(|call| {
                        call.call_id == call_id || call.call_id.starts_with(&prefix)
                    })
                })
                .map(|(handle, _)| handle.clone())
                .collect();
            for handle in &matched {
                let _ignored = remote.call(
                    fr_wire::services::subprocess::METHOD_TERMINATE,
                    &json!({ "handle": handle, "reason": reason }),
                );
            }
            return matched.len();
        }
        let handles: Vec<Arc<SubprocessHandle>> = {
            let table = self
                .subprocesses
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            table
                .values()
                .filter(|entry| {
                    entry.tool_call.as_ref().is_some_and(|call| {
                        call.call_id == call_id || call.call_id.starts_with(&prefix)
                    })
                })
                .map(|entry| Arc::clone(&entry.handle))
                .collect()
        };
        for handle in &handles {
            if let Some(reason) = reason {
                handle.record_kill_reason(reason);
            }
            handle.terminate();
        }
        handles.len()
    }
}
