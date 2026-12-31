use super::{ShellService, job_request, opt_str, parse_job_cancel, require_str};
use crate::jobs_local::JobHooks;
use crate::jobs_local::JobSpec;
use crate::jobs_local::LocalJobRegistry;
use crate::jobs_types::JobOutcome;
use crate::jobs_types::JobToolCall;
use serde_json::Value;
use serde_json::json;
use std::sync::Arc;
use std::sync::Mutex;

impl ShellService {
    /// The job registry the archive admission listeners read and stop.
    pub(crate) fn job_registry(&self) -> &LocalJobRegistry {
        &self.registry
    }

    /// Registers an externally driven job (the fr carrier for the dsh
    /// `jobs.start` closure face). The producer lives in another plugin
    /// and drives append/progress/settle over the jobs wire; the job's
    /// cancel hook forwards to the endpoint the caller supplied.
    pub(super) fn start_external_job(&self, request: &Value) -> Result<Value, String> {
        let kind = require_str(request, "kind", "jobs register")?;
        let label = require_str(request, "label", "jobs register")?;
        let owner = opt_str(request, "owner");
        let tool_call: Option<JobToolCall> = match request.get("toolCall") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                serde_json::from_value(value.clone())
                    .map_err(|error| format!("jobs register toolCall decode failed: {error}"))?,
            ),
        };
        let output_limit_bytes = match request.get("outputLimitBytes") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_f64()
                    .ok_or_else(|| "jobs register outputLimitBytes must be a number".to_owned())?,
            ),
        };
        let cancel = match request.get("cancel") {
            None | Some(Value::Null) => None,
            Some(value) => Some(parse_job_cancel(value)?),
        };
        let link = self.link;
        let job_spec = JobSpec {
            kind,
            label,
            owner,
            tool_call,
            output_limit_bytes,
            output: Vec::new(),
            run: Box::new(move |_handle| {
                let outcome_slot: Arc<Mutex<Option<JobOutcome>>> = Arc::new(Mutex::new(None));
                let cancel_link = link;
                let cancel_hook = Box::new(move |reason: Option<&str>| {
                    let Some(link) = cancel_link else {
                        return Ok(());
                    };
                    let Some(endpoint) = cancel.as_ref() else {
                        return Ok(());
                    };
                    let mut payload = endpoint.payload.clone();
                    if let Some(reason) = reason
                        && let Some(object) = payload.as_object_mut()
                    {
                        object.insert("reason".to_owned(), json!(reason));
                    }
                    let bytes = serde_json::to_vec(&payload)
                        .map_err(|error| format!("job cancel encode failed: {error}"))?;
                    link.require(&endpoint.service, endpoint.method, &bytes)
                        .map(|_| ())
                        .map_err(|error| format!("job cancel failed: {error}"))
                });
                let outcome_for_done = Arc::clone(&outcome_slot);
                Ok(JobHooks {
                    cancel: cancel_hook,
                    done: Box::new(move || {
                        outcome_for_done
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .take()
                            .unwrap_or_else(|| JobOutcome {
                                status: crate::jobs_types::JobStatus::Failed,
                                detail: Some("external job settled without an outcome".to_owned()),
                                result: None,
                            })
                    }),
                })
            }),
        };
        let job_id = self.registry.start(job_spec)?;
        Ok(json!({ "jobId": job_id }))
    }
    /// Serves the `'jobs'` 1000+ band (the registry's fence and
    /// validation texts ride through verbatim; the 1009-1013 web band
    /// projects the dsh job-controller faces).
    #[expect(
        clippy::too_many_lines,
        reason = "the band table mirrors the wire face one arm per method; splitting it would hide the correspondence"
    )]
    pub(super) fn serve_jobs(&self, method: u32, request: &Value) -> Result<Value, String> {
        match method {
            1000 => Ok(json!({
                "plugin": crate::plugin_shell::PLUGIN_NAME,
                "service": "jobs",
                "methods": [
                    "describe", "list", "get", "read", "readAt", "kill", "wait", "remove",
                    "killByToolCall",
                ],
            })),
            1001 => {
                let caller = opt_str(request, "caller");
                let jobs = self.registry.list(caller.as_deref());
                serde_json::to_value(jobs)
                    .map(|jobs| json!({ "jobs": jobs }))
                    .map_err(|error| format!("jobs reply encode failed: {error}"))
            }
            1002 => {
                let (id, caller) = job_request(request)?;
                let view = self.registry.get(&id, caller.as_deref())?;
                serde_json::to_value(view)
                    .map_err(|error| format!("jobs reply encode failed: {error}"))
            }
            1003 => {
                let (id, caller) = job_request(request)?;
                let read = self.registry.read(&id, caller.as_deref())?;
                serde_json::to_value(read)
                    .map_err(|error| format!("jobs reply encode failed: {error}"))
            }
            1004 => {
                let id = require_str(request, "id", "jobs readAt")?;
                let caller = opt_str(request, "caller");
                let from = request
                    .get("from")
                    .and_then(Value::as_f64)
                    .ok_or_else(|| "jobs readAt payload requires from".to_owned())?;
                let read = self.registry.read_at(&id, from, caller.as_deref())?;
                serde_json::to_value(read)
                    .map_err(|error| format!("jobs reply encode failed: {error}"))
            }
            1005 => {
                let id = require_str(request, "id", "jobs kill")?;
                let caller = opt_str(request, "caller");
                let reason = opt_str(request, "reason");
                let result = self
                    .registry
                    .kill(&id, caller.as_deref(), reason.as_deref())?;
                Ok(json!({ "result": result }))
            }
            1006 => {
                let id = require_str(request, "id", "jobs wait")?;
                let caller = opt_str(request, "caller");
                let timeout_ms = request
                    .get("timeout_ms")
                    .and_then(Value::as_f64)
                    .ok_or_else(|| "jobs wait payload requires timeout_ms".to_owned())?;
                let view = self.registry.wait(&id, timeout_ms, caller.as_deref())?;
                serde_json::to_value(view)
                    .map_err(|error| format!("jobs reply encode failed: {error}"))
            }
            1007 => {
                let (id, caller) = job_request(request)?;
                self.registry.remove(&id, caller.as_deref())?;
                Ok(json!({}))
            }
            1008 => {
                let call_id = require_str(request, "call_id", "jobs killByToolCall")?;
                let reason = opt_str(request, "reason");
                let killed = self.registry.kill_by_tool_call(&call_id, reason.as_deref());
                // The Q16b-3A carrier leg: the same call id kills the
                // bound subprocess handles (the search tools' foreground
                // spawns); "requested" wins over the jobs word so one
                // live target reports the kill. The sweep runs even when
                // one job producer reports a cancel failure.
                let swept = self.sweep_subprocesses_by_tool_call(&call_id, reason.as_deref());
                let result = killed?;
                let word = if swept > 0 && result == "absent" {
                    "requested"
                } else {
                    result
                };
                Ok(json!({ "result": word }))
            }
            // ---- the W4-c web observation band (1010-1013; the dsh
            // job-controller faces; the lifecycle subscribe/open mints
            // their generations at 1009/1011) ----
            1009 => {
                let session = opt_str(request, "sessionId");
                let (token, cursor) = self.registry.lifecycle_subscribe(session.as_deref());
                Ok(json!({ "token": token, "cursor": cursor }))
            }
            1010 => {
                let token = request
                    .get("token")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| "jobs rows payload requires token".to_owned())?;
                self.registry.lifecycle_rows(token).ok_or_else(|| {
                    format!("jobs rows: feed {token} is not open")
                }).map(|(changed, cursor, rows)| {
                    json!({ "changed": changed, "cursor": cursor, "rows": rows.unwrap_or_default() })
                })
            }
            1011 => {
                let session = opt_str(request, "sessionId");
                let job_id = require_str(request, "jobId", "jobs follow")?;
                let from = request.get("from").and_then(Value::as_f64);
                let (token, opened, cursor) = self
                    .registry
                    .follow_open(session.as_deref(), &job_id, from)
                    .map_err(|error| {
                        json!({ "error": {
                            "code": "job/not-found",
                            "message": error,
                            "details": { "jobId": job_id },
                        }})
                    })
                    .map_err(|envelope| {
                        serde_json::to_string(&envelope)
                            .unwrap_or_else(|_| "jobs follow refused".to_owned())
                    })?;
                Ok(json!({ "token": token, "opened": opened, "cursor": cursor }))
            }
            1012 => {
                let token = request
                    .get("token")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| "jobs follow poll payload requires token".to_owned())?;
                self.registry.follow_poll(token).ok_or_else(|| {
                    format!("jobs follow poll: feed {token} is not open")
                }).map(|(frames, cursor, closed)| {
                    json!({ "frames": frames, "cursor": cursor, "closed": closed })
                })
            }
            1014 => self.start_external_job(request),
            1015 => {
                let id = request
                    .get("jobId")
                    .or_else(|| request.get("id"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| "jobs append payload requires jobId".to_owned())?;
                let text = require_str(request, "text", "jobs append")?;
                let channel = match opt_str(request, "channel").as_deref() {
                    None | Some("stdout") => None,
                    Some("stderr") => Some(crate::jobs_types::JobChannel::Stderr),
                    Some("log") => Some(crate::jobs_types::JobChannel::Log),
                    Some(other) => return Err(format!("jobs append: unknown channel {other}")),
                };
                self.registry.external_append(id, &text, channel);
                Ok(json!({}))
            }
            1016 => {
                let id = request
                    .get("jobId")
                    .or_else(|| request.get("id"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| "jobs progress payload requires jobId".to_owned())?;
                let line = require_str(request, "line", "jobs progress")?;
                self.registry.external_progress(id, &line);
                Ok(json!({}))
            }
            1017 => {
                let id = request
                    .get("jobId")
                    .or_else(|| request.get("id"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| "jobs settle payload requires jobId".to_owned())?;
                let outcome = request
                    .get("outcome")
                    .ok_or_else(|| "jobs settle payload requires outcome".to_owned())?;
                let status = match outcome.get("status").and_then(Value::as_str) {
                    Some("completed") => crate::jobs_types::JobStatus::Completed,
                    Some("killed") => crate::jobs_types::JobStatus::Killed,
                    Some("failed") => crate::jobs_types::JobStatus::Failed,
                    Some(other) => {
                        return Err(format!("jobs settle: invalid terminal status {other}"));
                    }
                    None => return Err("jobs settle: outcome requires status".to_owned()),
                };
                let detail = outcome
                    .get("detail")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let result = outcome
                    .get("result")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                self.registry.external_settle(
                    id,
                    JobOutcome {
                        status,
                        detail,
                        result,
                    },
                );
                Ok(json!({}))
            }
            1013 => {
                let session_id = require_str(request, "sessionId", "jobs web kill")?;
                let job_id = require_str(request, "jobId", "jobs web kill")?;
                // The fenced read first: unknown and foreign jobs answer
                // the same job/not-found value (the dsh one-story arm).
                if self.registry.get(&job_id, Some(&session_id)).is_err() {
                    return Ok(json!({ "error": {
                        "code": "job/not-found",
                        "message": "the session's job list no longer carries a killable row under that id",
                        "details": { "sessionId": session_id, "jobId": job_id },
                    }}));
                }
                let outcome = self
                    .registry
                    .kill(&job_id, Some(&session_id), Some("cancelled by the user"))
                    .map_err(|error| format!("jobs web kill: {error}"))?;
                Ok(json!({ "outcome": outcome }))
            }
            other => Err(format!("unknown jobs method {other}")),
        }
    }
}
