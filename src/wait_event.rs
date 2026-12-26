//! Built-in event listener / wait tool (`wait_event`) for SSMCP.
//! Polls a mounted shell command or path until a trigger condition fires or a timeout expires.

use std::{
    future::Future,
    time::{Duration, Instant},
};

use serde::Deserialize;
use serde_json::{Value, json};

pub(crate) const DEFAULT_TIMEOUT_MS: u64 = 30_000;
pub(crate) const MIN_TIMEOUT_MS: u64 = 100;
pub(crate) const MAX_TIMEOUT_MS: u64 = 300_000;
pub(crate) const DEFAULT_POLL_INTERVAL_MS: u64 = 2_000;
pub(crate) const MIN_POLL_INTERVAL_MS: u64 = 100;
pub(crate) const MAX_POLL_INTERVAL_MS: u64 = 60_000;

pub(crate) fn tool() -> Value {
    json!({
        "name": "wait_event",
        "annotations": {
            "readOnlyHint": false,
            "destructiveHint": false,
            "openWorldHint": true
        },
        "description": "Listen and wait for an event until a condition triggers or timeout_ms expires. Poll a mounted shell command (command + optional interpreter), watch a mounted path for changes (path + mode: stat|read|ls), or wait quietly until timeout.",
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "command": {
                    "type": "string",
                    "minLength": 1,
                    "description": "Mounted shell operation to poll (e.g. exec /_users/OWNER/phone/android/events_recent {}), or a complete script when interpreter is set."
                },
                "interpreter": {
                    "type": "string",
                    "minLength": 1,
                    "description": "Mounted executable path (e.g. /_users/OWNER/phone/bash; legacy /_hosts/phone/bash is deprecated). Runs command verbatim with -c on that device."
                },
                "path": {
                    "type": "string",
                    "minLength": 1,
                    "description": "Mounted file or directory path to watch. Mutually exclusive with command/interpreter."
                },
                "mode": {
                    "type": "string",
                    "enum": ["stat", "read", "ls"],
                    "default": "stat",
                    "description": "Inspection mode when watching path."
                },
                "trigger": {
                    "type": "string",
                    "enum": ["change", "non_empty", "contains", "equals"],
                    "description": "Trigger condition. Defaults to change when path is set, or non_empty when command is set."
                },
                "match_text": {
                    "type": "string",
                    "description": "Substring (for trigger=contains) or exact trimmed text (for trigger=equals) to match."
                },
                "baseline": {
                    "type": "string",
                    "description": "Optional initial snapshot for trigger=change. If omitted, the first poll establishes the baseline."
                },
                "timeout_ms": {
                    "type": "integer",
                    "minimum": MIN_TIMEOUT_MS,
                    "maximum": MAX_TIMEOUT_MS,
                    "default": DEFAULT_TIMEOUT_MS,
                    "description": "Maximum wait duration in milliseconds (100-300000, default 30000)."
                },
                "poll_interval_ms": {
                    "type": "integer",
                    "minimum": MIN_POLL_INTERVAL_MS,
                    "maximum": MAX_POLL_INTERVAL_MS,
                    "default": DEFAULT_POLL_INTERVAL_MS,
                    "description": "Polling interval in milliseconds between checks (100-60000, default 2000)."
                },
                "return_on_error": {
                    "type": "boolean",
                    "default": false,
                    "description": "Stop immediately if a probe returns an error instead of retrying until timeout."
                }
            }
        }
    })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawArgs {
    command: Option<String>,
    interpreter: Option<String>,
    path: Option<String>,
    mode: Option<String>,
    trigger: Option<String>,
    match_text: Option<String>,
    baseline: Option<String>,
    timeout_ms: Option<u64>,
    poll_interval_ms: Option<u64>,
    return_on_error: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Trigger {
    Change,
    NonEmpty,
    Contains(String),
    Equals(String),
}

impl Trigger {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Change => "change",
            Self::NonEmpty => "non_empty",
            Self::Contains(_) => "contains",
            Self::Equals(_) => "equals",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Request {
    pub(crate) probe_command: Option<String>,
    pub(crate) trigger: Trigger,
    pub(crate) baseline: Option<String>,
    pub(crate) timeout: Duration,
    pub(crate) poll_interval: Duration,
    pub(crate) return_on_error: bool,
}

impl Request {
    pub(crate) fn parse(arguments: &Value) -> std::result::Result<Self, String> {
        let raw: RawArgs = serde_json::from_value(if arguments.is_null() {
            json!({})
        } else {
            arguments.clone()
        })
        .map_err(|err| format!("invalid wait_event arguments: {err}"))?;

        let timeout_ms = raw.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
        if !(MIN_TIMEOUT_MS..=MAX_TIMEOUT_MS).contains(&timeout_ms) {
            return Err(format!(
                "timeout_ms must be between {MIN_TIMEOUT_MS} and {MAX_TIMEOUT_MS}"
            ));
        }

        let poll_interval_ms = raw.poll_interval_ms.unwrap_or(DEFAULT_POLL_INTERVAL_MS);
        if !(MIN_POLL_INTERVAL_MS..=MAX_POLL_INTERVAL_MS).contains(&poll_interval_ms) {
            return Err(format!(
                "poll_interval_ms must be between {MIN_POLL_INTERVAL_MS} and {MAX_POLL_INTERVAL_MS}"
            ));
        }

        if raw.path.is_some() && (raw.command.is_some() || raw.interpreter.is_some()) {
            return Err("path cannot be combined with command or interpreter".to_owned());
        }
        if raw.interpreter.is_some() && raw.command.is_none() {
            return Err("interpreter requires command".to_owned());
        }
        if raw.mode.is_some() && raw.path.is_none() {
            return Err("mode requires path".to_owned());
        }

        let is_path_watch = raw.path.is_some();
        let probe_command = if let Some(path) = raw.path {
            let trimmed = path.trim();
            if trimmed.is_empty() {
                return Err("path must not be empty".to_owned());
            }
            let mode = raw.mode.as_deref().unwrap_or("stat");
            if !matches!(mode, "stat" | "read" | "ls") {
                return Err("mode must be one of: stat, read, ls".to_owned());
            }
            Some(format!("{mode} {}", json!({"path": trimmed})))
        } else if let Some(command) = raw.command {
            if command.trim().is_empty() {
                return Err("command must not be empty".to_owned());
            }
            let mut shell_args = json!({"command": command});
            if let Some(interpreter) = raw.interpreter {
                if interpreter.trim().is_empty() {
                    return Err("interpreter must not be empty".to_owned());
                }
                shell_args["interpreter"] = json!(interpreter);
            }
            let expanded =
                crate::shell_program::tool_command(&shell_args).map_err(|err| err.to_owned())?;
            Some(expanded.into_owned())
        } else {
            None
        };

        let default_trigger = if is_path_watch { "change" } else { "non_empty" };

        let trigger_name = raw.trigger.as_deref().unwrap_or(default_trigger);
        let trigger = match trigger_name {
            "change" => Trigger::Change,
            "non_empty" => Trigger::NonEmpty,
            "contains" => {
                let needle = raw
                    .match_text
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "trigger=contains requires non-empty match_text".to_owned())?;
                Trigger::Contains(needle)
            }
            "equals" => {
                let expected = raw
                    .match_text
                    .ok_or_else(|| "trigger=equals requires match_text".to_owned())?;
                Trigger::Equals(expected)
            }
            other => {
                return Err(format!(
                    "unsupported trigger '{other}'; expected one of: change, non_empty, contains, equals"
                ));
            }
        };

        Ok(Self {
            probe_command,
            trigger,
            baseline: raw.baseline,
            timeout: Duration::from_millis(timeout_ms),
            poll_interval: Duration::from_millis(poll_interval_ms),
            return_on_error: raw.return_on_error.unwrap_or(false),
        })
    }
}

fn extract_probe_output(result: &Value) -> String {
    if let Some(structured) = result.get("structuredContent")
        && structured.get("exitCode").is_some()
        && let Some(stdout) = structured.get("stdout").and_then(Value::as_str)
    {
        return stdout.to_owned();
    }
    extract_text(result)
}

fn extract_text(result: &Value) -> String {
    if let Some(items) = result["content"].as_array() {
        let mut parts = Vec::new();
        for item in items {
            if item["type"] == "text"
                && let Some(text) = item["text"].as_str()
            {
                parts.push(text);
            }
        }
        if !parts.is_empty() {
            return parts.join("\n");
        }
    }
    if let Some(structured) = result.get("structuredContent")
        && !structured.is_null()
    {
        return structured.to_string();
    }
    String::new()
}

fn format_response(payload: Value, is_error: bool) -> Value {
    let text = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_owned());
    let mut response = json!({
        "content": [{"type": "text", "text": text}],
        "structuredContent": payload
    });
    if is_error {
        response["isError"] = json!(true);
    }
    response
}

pub(crate) async fn run<F, Fut>(request: Request, mut probe: F) -> Value
where
    F: FnMut(&str) -> Fut,
    Fut: Future<Output = std::result::Result<Value, String>>,
{
    let start = Instant::now();
    let Some(cmd) = request.probe_command.as_deref() else {
        tokio::time::sleep(request.timeout).await;
        return format_response(
            json!({
                "triggered": false,
                "reason": "timeout",
                "elapsed_ms": start.elapsed().as_millis() as u64,
                "polls": 0
            }),
            false,
        );
    };

    let mut polls: u64 = 0;
    let mut baseline = request.baseline.clone();
    let mut last_output: Option<String> = None;
    let mut last_error: Option<String>;

    loop {
        let remaining_before_probe = request.timeout.saturating_sub(start.elapsed());
        if remaining_before_probe.is_zero() {
            let mut payload = json!({
                "triggered": false,
                "reason": "timeout",
                "trigger": request.trigger.as_str(),
                "elapsed_ms": start.elapsed().as_millis() as u64,
                "polls": polls
            });
            if let Some(output) = last_output {
                payload["last_output"] = json!(output);
            }
            return format_response(payload, false);
        }
        polls += 1;
        let probed = match tokio::time::timeout(remaining_before_probe, probe(cmd)).await {
            Ok(outcome) => outcome,
            Err(_) => {
                let mut payload = json!({
                    "triggered": false,
                    "reason": "timeout",
                    "trigger": request.trigger.as_str(),
                    "elapsed_ms": start.elapsed().as_millis() as u64,
                    "polls": polls,
                    "last_error": "probe timed out"
                });
                if let Some(output) = last_output {
                    payload["last_output"] = json!(output);
                }
                return format_response(payload, false);
            }
        };
        match probed {
            Ok(result) if result["isError"] == true => {
                let err_text = extract_text(&result);
                last_error = Some(if err_text.is_empty() {
                    "probe returned tool error".to_owned()
                } else {
                    err_text
                });
                if request.return_on_error {
                    return format_response(
                        json!({
                            "triggered": false,
                            "reason": "error",
                            "trigger": request.trigger.as_str(),
                            "elapsed_ms": start.elapsed().as_millis() as u64,
                            "polls": polls,
                            "error": last_error
                        }),
                        true,
                    );
                }
            }
            Err(err) => {
                last_error = Some(err);
                if request.return_on_error {
                    return format_response(
                        json!({
                            "triggered": false,
                            "reason": "error",
                            "trigger": request.trigger.as_str(),
                            "elapsed_ms": start.elapsed().as_millis() as u64,
                            "polls": polls,
                            "error": last_error
                        }),
                        true,
                    );
                }
            }
            Ok(result) => {
                let text = extract_probe_output(&result);
                last_error = None;
                match &request.trigger {
                    Trigger::NonEmpty => {
                        if !text.trim().is_empty() {
                            return format_response(
                                json!({
                                    "triggered": true,
                                    "reason": "non_empty",
                                    "trigger": "non_empty",
                                    "elapsed_ms": start.elapsed().as_millis() as u64,
                                    "polls": polls,
                                    "output": text
                                }),
                                false,
                            );
                        }
                    }
                    Trigger::Contains(needle) => {
                        if text.contains(needle.as_str()) {
                            return format_response(
                                json!({
                                    "triggered": true,
                                    "reason": "matched",
                                    "trigger": "contains",
                                    "elapsed_ms": start.elapsed().as_millis() as u64,
                                    "polls": polls,
                                    "output": text
                                }),
                                false,
                            );
                        }
                    }
                    Trigger::Equals(expected) => {
                        if text.trim() == expected.trim() {
                            return format_response(
                                json!({
                                    "triggered": true,
                                    "reason": "matched",
                                    "trigger": "equals",
                                    "elapsed_ms": start.elapsed().as_millis() as u64,
                                    "polls": polls,
                                    "output": text
                                }),
                                false,
                            );
                        }
                    }
                    Trigger::Change => {
                        if let Some(prev) = &baseline {
                            if prev.as_str() != text.as_str() {
                                return format_response(
                                    json!({
                                        "triggered": true,
                                        "reason": "changed",
                                        "trigger": "change",
                                        "elapsed_ms": start.elapsed().as_millis() as u64,
                                        "polls": polls,
                                        "previous_output": prev,
                                        "output": text
                                    }),
                                    false,
                                );
                            }
                        } else {
                            baseline = Some(text.clone());
                        }
                    }
                }
                last_output = Some(text);
            }
        }

        let remaining = request.timeout.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            let mut payload = json!({
                "triggered": false,
                "reason": "timeout",
                "trigger": request.trigger.as_str(),
                "elapsed_ms": start.elapsed().as_millis() as u64,
                "polls": polls
            });
            if let Some(output) = last_output {
                payload["last_output"] = json!(output);
            }
            if let Some(error) = last_error {
                payload["last_error"] = json!(error);
            }
            return format_response(payload, false);
        }
        tokio::time::sleep(request.poll_interval.min(remaining)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    fn ok_text(text: &str) -> Value {
        json!({"content": [{"type": "text", "text": text}]})
    }

    #[test]
    fn parse_validates_arguments() {
        assert!(Request::parse(&json!({"path": "/a", "command": "ls /a"})).is_err());
        assert!(Request::parse(&json!({"interpreter": "/bash"})).is_err());
        assert!(Request::parse(&json!({"mode": "read"})).is_err());
        assert!(Request::parse(&json!({"command": "ls", "trigger": "contains"})).is_err());
        assert!(Request::parse(&json!({"timeout_ms": 50})).is_err());
        assert!(Request::parse(&json!({"timeout_ms": 999_999})).is_err());
        assert!(Request::parse(&json!({"poll_interval_ms": 10})).is_err());

        let req = Request::parse(&json!({"path": "/_hosts/phone/a", "mode": "read"})).unwrap();
        assert_eq!(req.trigger, Trigger::Change);
        assert!(req.probe_command.unwrap().starts_with("read "));

        let req = Request::parse(&json!({
            "command": "echo hi",
            "interpreter": "/_hosts/light/bash"
        }))
        .unwrap();
        assert_eq!(req.trigger, Trigger::NonEmpty);
        assert!(req.probe_command.unwrap().starts_with("exec "));
    }

    #[tokio::test]
    async fn triggers_on_non_empty_second_poll() {
        let req = Request::parse(&json!({
            "command": "ls /events",
            "timeout_ms": 2000,
            "poll_interval_ms": 100
        }))
        .unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let res = run(req, move |_| {
            let n = count.fetch_add(1, Ordering::SeqCst);
            async move {
                if n == 0 {
                    Ok(ok_text("   "))
                } else {
                    Ok(ok_text("new wechat message"))
                }
            }
        })
        .await;
        assert_eq!(res["structuredContent"]["triggered"], true);
        assert_eq!(res["structuredContent"]["reason"], "non_empty");
        assert_eq!(res["structuredContent"]["polls"], 2);
        assert_eq!(res["structuredContent"]["output"], "new wechat message");
    }

    #[tokio::test]
    async fn triggers_on_change_with_auto_baseline() {
        let req = Request::parse(&json!({
            "path": "/_hosts/phone/inbox",
            "timeout_ms": 2000,
            "poll_interval_ms": 100
        }))
        .unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let res = run(req, move |_| {
            let n = count.fetch_add(1, Ordering::SeqCst);
            async move {
                if n < 2 {
                    Ok(ok_text("v1"))
                } else {
                    Ok(ok_text("v2"))
                }
            }
        })
        .await;
        assert_eq!(res["structuredContent"]["triggered"], true);
        assert_eq!(res["structuredContent"]["reason"], "changed");
        assert_eq!(res["structuredContent"]["polls"], 3);
        assert_eq!(res["structuredContent"]["previous_output"], "v1");
        assert_eq!(res["structuredContent"]["output"], "v2");
    }

    #[tokio::test]
    async fn triggers_on_contains_and_retries_transient_error() {
        let req = Request::parse(&json!({
            "command": "check",
            "trigger": "contains",
            "match_text": "AI Hub",
            "timeout_ms": 2000,
            "poll_interval_ms": 100
        }))
        .unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let res = run(req, move |_| {
            let n = count.fetch_add(1, Ordering::SeqCst);
            async move {
                if n == 0 {
                    Err("transient disconnect".to_owned())
                } else {
                    Ok(ok_text("AI Hub: hello neon"))
                }
            }
        })
        .await;
        assert_eq!(res["structuredContent"]["triggered"], true);
        assert_eq!(res["structuredContent"]["reason"], "matched");
        assert_eq!(res["structuredContent"]["polls"], 2);
    }

    #[tokio::test]
    async fn times_out_cleanly() {
        let req = Request::parse(&json!({
            "command": "check",
            "timeout_ms": 220,
            "poll_interval_ms": 100
        }))
        .unwrap();
        let res = run(req, |_| async { Ok(ok_text("")) }).await;
        assert_eq!(res["structuredContent"]["triggered"], false);
        assert_eq!(res["structuredContent"]["reason"], "timeout");
        assert!(res["structuredContent"]["polls"].as_u64().unwrap() >= 2);
    }

    #[tokio::test]
    async fn returns_immediately_on_error_when_requested() {
        let req = Request::parse(&json!({
            "command": "check",
            "timeout_ms": 2000,
            "poll_interval_ms": 100,
            "return_on_error": true
        }))
        .unwrap();
        let res = run(req, |_| async { Err("boom".to_owned()) }).await;
        assert_eq!(res["isError"], true);
        assert_eq!(res["structuredContent"]["reason"], "error");
        assert_eq!(res["structuredContent"]["polls"], 1);
    }

    #[tokio::test]
    async fn pure_wait_without_probe_sleeps_until_timeout() {
        let req = Request::parse(&json!({"timeout_ms": 120})).unwrap();
        let res = run(req, |_| async { Ok(ok_text("unused")) }).await;
        assert_eq!(res["structuredContent"]["triggered"], false);
        assert_eq!(res["structuredContent"]["reason"], "timeout");
        assert_eq!(res["structuredContent"]["polls"], 0);
        assert!(res["structuredContent"]["elapsed_ms"].as_u64().unwrap() >= 100);
    }

    #[tokio::test]
    async fn hanging_probe_respects_timeout() {
        let req = Request::parse(&json!({
            "command": "stat /slow",
            "timeout_ms": 120,
            "poll_interval_ms": 100
        }))
        .unwrap();
        let response = run(req, |_| async {
            tokio::time::sleep(Duration::from_secs(5)).await;
            Ok(json!({"content": [{"type": "text", "text": "late"}]}))
        })
        .await;
        assert_eq!(response["structuredContent"]["triggered"], false);
        assert_eq!(response["structuredContent"]["reason"], "timeout");
        assert_eq!(
            response["structuredContent"]["last_error"],
            "probe timed out"
        );
        assert!(
            response["structuredContent"]["elapsed_ms"]
                .as_u64()
                .unwrap()
                < 1000
        );
    }

    #[tokio::test]
    async fn interpreter_equals_and_non_empty_inspect_stdout_not_exit_wrapper() {
        let req_eq = Request::parse(&json!({
            "command": "echo ok-42",
            "interpreter": "/bash",
            "trigger": "equals",
            "match_text": "ok-42",
            "timeout_ms": 1000,
            "poll_interval_ms": 100
        }))
        .unwrap();
        let res_eq = run(req_eq, |_| async {
            Ok(json!({
                "content": [{"type": "text", "text": "Exit status: exit status: 0

stdout:
ok-42


stderr:
"}],
                "structuredContent": {"exitCode": 0, "stdout": "ok-42
            ", "stderr": ""},
                "isError": false
            }))
        })
        .await;
        assert_eq!(res_eq["structuredContent"]["triggered"], true);
        assert_eq!(res_eq["structuredContent"]["reason"], "matched");
        assert_eq!(
            res_eq["structuredContent"]["output"],
            "ok-42
"
        );

        let req_ne = Request::parse(&json!({
            "command": "true",
            "interpreter": "/bash",
            "trigger": "non_empty",
            "timeout_ms": 220,
            "poll_interval_ms": 100
        }))
        .unwrap();
        let res_ne = run(req_ne, |_| async {
            Ok(json!({
                "content": [{"type": "text", "text": "Exit status: exit status: 0

stdout:


stderr:
"}],
                "structuredContent": {"exitCode": 0, "stdout": "", "stderr": ""},
                "isError": false
            }))
        })
        .await;
        assert_eq!(res_ne["structuredContent"]["triggered"], false);
        assert_eq!(res_ne["structuredContent"]["reason"], "timeout");
    }
}
