//! Compose mounted operations. Only an explicitly selected executable interprets
//! a script. The receiver never evaluates command text or interpolates pipe data.
use std::{borrow::Cow, collections::VecDeque};

use serde_json::{Value, json};

pub(crate) const HELP: &str = "\
exec PATH -- SCRIPT          Run the remaining script with a mounted interpreter (-c)
A shell tool call with interpreter=PATH passes command verbatim as SCRIPT.
Chain mounted operations with &&, ||, ; or newlines. Pipe text with | exec PATH.
Use JSON for paths containing operators, e.g. read {\"path\":\"/a;b\"}.
Example: read /notes | exec /bash -- grep -i todo | head";

pub(crate) fn tool() -> Value {
    json!({
        "name":"shell",
        // A mounted interpreter can change files and contact external services.
        "annotations":{"readOnlyHint":false,"destructiveHint":true,"openWorldHint":true},
        "description":"Operate authorized mounts. Use help for syntax. Chain operations with &&, ||, ; or | exec. For full shell syntax use interpreter or exec PATH -- SCRIPT.",
        "inputSchema":{
            "type":"object",
            "properties":{
                "command":{"type":"string","description":"Mounted operations, or a complete script when interpreter is set."},
                "interpreter":{"type":"string","minLength":1,"description":"Mounted executable path, e.g. /_hosts/light/bash. Runs command unchanged with -c on that device."}
            },
            "required":["command"],"additionalProperties":false
        }
    })
}

fn split(input: &str) -> (&str, &str) {
    input
        .split_once(char::is_whitespace)
        .map_or((input, ""), |(word, rest)| (word, rest.trim_start()))
}

fn script(path: &str, text: &str) -> String {
    format!(
        "exec {}",
        json!({"path":path, "args":{"args":["-c", text]}})
    )
}

// Consume the script before looking for list operators or trimming trailing
// whitespace. A heredoc, line continuation or quoted argument may need it.
fn shorthand(command: &str) -> Option<String> {
    let (verb, tail) = split(command.trim_start());
    if verb != "exec" || tail.starts_with('{') {
        return None;
    }
    let (path, rest) = split(tail);
    if path.contains([';', '|', '&']) {
        return None;
    }
    let text = rest.strip_prefix("--")?.strip_prefix(char::is_whitespace)?;
    Some(script(path, text))
}

pub(crate) fn expand(command: &str) -> Cow<'_, str> {
    let (verb, rest) = split(command.trim_start());
    if verb == "resume" {
        let (context, tail) = split(rest);
        if let Some(exec) = shorthand(tail) {
            return Cow::Owned(format!("resume {context} {exec}"));
        }
    }
    shorthand(command).map_or(Cow::Borrowed(command), Cow::Owned)
}

pub(crate) fn tool_command(args: &Value) -> Result<Cow<'_, str>, &'static str> {
    let command = args["command"].as_str().ok_or("command must be a string")?;
    if let Some(path) = args.get("interpreter") {
        let path = path
            .as_str()
            .filter(|path| !path.trim().is_empty())
            .ok_or("interpreter must be a nonempty mounted path")?;
        if args.get("file").is_some() {
            return Err("interpreter cannot be combined with a file input");
        }
        return Ok(Cow::Owned(script(path, command)));
    }
    Ok(expand(command))
}

#[derive(Clone, Copy, PartialEq)]
enum Gate {
    Always,
    Success,
    Failure,
    Pipe,
}

struct Stage {
    gate: Gate,
    command: String,
}

#[derive(Default)]
pub(crate) struct Program {
    stages: VecDeque<Stage>,
    stdout: String,
    stderr: String,
    stdout_truncated: bool,
    stderr_truncated: bool,
    status: i64,
    pipe: Option<String>,
}

const MAX_STAGES: usize = 32;
const MAX_TEXT: usize = 256 * 1024;

fn operator(input: &str) -> Option<usize> {
    let end = input.find([';', '|', '\n']);
    input[..end.unwrap_or(input.len())].find("&&").or(end)
}

fn boundary(input: &str) -> Result<usize, &'static str> {
    let Some(index) = operator(input) else {
        return Ok(input.len());
    };
    // JSON quotes paths and arguments. Consume the entire value, including
    // nested arrays, strings, escaped quotes and formatting newlines.
    let (verb, rest) = split(input);
    let arg = if verb == "exec" && !rest.starts_with('{') {
        split(rest).1
    } else {
        rest
    };
    let start = input.len() - arg.len();
    if !arg.starts_with('{') || (index < start && !input[index..start].trim().is_empty()) {
        return Ok(index);
    }
    let mut stream = serde_json::Deserializer::from_str(arg).into_iter::<Value>();
    stream
        .next()
        .ok_or("missing JSON arguments")?
        .map_err(|_| "invalid JSON arguments")?;
    let end = start + stream.byte_offset();
    Ok(operator(&input[end..]).map_or(input.len(), |offset| end + offset))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ExecuteFile {
    path: String,
    #[serde(default = "empty_arguments")]
    args: Value,
}

fn empty_arguments() -> Value {
    json!({})
}

pub(crate) fn execution_arguments(input: &str) -> Result<(String, Value), &'static str> {
    let (path, args) = if input.starts_with('{') {
        let file: ExecuteFile =
            serde_json::from_str(input).map_err(|_| "invalid execution arguments")?;
        (file.path, file.args)
    } else {
        let (path, data) = split(input);
        let args = if data.is_empty() {
            json!({})
        } else {
            serde_json::from_str(data).map_err(|_| "invalid execution arguments")?
        };
        (path.to_owned(), args)
    };
    if path.is_empty() || !args.is_object() {
        return Err("provide an executable path and a JSON argument object");
    }
    Ok((path, args))
}

fn pipe_target(command: &str) -> Result<(String, Value), &'static str> {
    let (verb, input) = split(command);
    if verb != "exec" {
        return Err("pipe into exec PATH [JSON] or exec PATH -- SCRIPT");
    }
    let (path, args) = execution_arguments(input)?;
    if args.get("stdin").is_some() {
        return Err("cannot combine a pipe with explicit stdin");
    }
    Ok((path, args))
}

impl Program {
    pub(crate) fn parse(input: &str) -> Result<Option<Self>, &'static str> {
        if !input.trim().contains([';', '|', '\n']) && !input.contains("&&") {
            return Ok(None);
        }
        let mut rest = input.trim_start();
        let mut gate = Gate::Always;
        let mut stages = VecDeque::new();
        while !rest.is_empty() {
            if stages.len() >= MAX_STAGES {
                return Err("at most 32 mounted operations per call");
            }
            let (command, tail) = if let Some(exec) = shorthand(rest) {
                (exec, "")
            } else {
                let (command, tail) = rest.split_at(boundary(rest)?);
                (command.trim().to_owned(), tail)
            };
            if stages.is_empty() && tail.trim().is_empty() {
                return Ok(None);
            }
            let (verb, _) = split(&command);
            if !matches!(
                verb,
                "ls" | "stat"
                    | "pwd"
                    | "read"
                    | "cd"
                    | "write"
                    | "create"
                    | "edit"
                    | "append"
                    | "exec"
            ) {
                return Err(
                    "expected a mounted operation; use exec PATH -- SCRIPT for shell syntax",
                );
            }
            if gate == Gate::Pipe {
                pipe_target(&command)?;
            } else if verb == "exec" {
                execution_arguments(split(&command).1)?;
            }
            stages.push_back(Stage { gate, command });
            if tail.is_empty() {
                break;
            }
            let (next, after) = if let Some(after) = tail.strip_prefix("&&") {
                (Gate::Success, after)
            } else if let Some(after) = tail.strip_prefix("||") {
                (Gate::Failure, after)
            } else if let Some(after) = tail.strip_prefix('|') {
                (Gate::Pipe, after)
            } else {
                (Gate::Always, &tail[1..])
            };
            gate = next;
            rest = after.trim_start();
            if rest.is_empty() && gate != Gate::Always {
                return Err("missing operation after shell operator");
            }
        }
        Ok(Some(Self {
            stages,
            ..Self::default()
        }))
    }

    pub(crate) fn needs_relay(&self) -> bool {
        let decorate_root = !self.changes_directory();
        self.stages.iter().any(|stage| {
            let (verb, input) = split(&stage.command);
            let object = input
                .starts_with('{')
                .then(|| serde_json::from_str::<Value>(input).ok())
                .flatten();
            let path = object
                .as_ref()
                .and_then(|v| v["path"].as_str())
                .unwrap_or_else(|| split(input).0);
            path == "/_hosts"
                || path.starts_with("/_hosts/")
                || (decorate_root && verb == "ls" && matches!(path, "/" | ""))
        })
    }

    pub(crate) fn changes_directory(&self) -> bool {
        self.stages
            .iter()
            .any(|stage| split(&stage.command).0 == "cd")
    }

    pub(crate) fn next_command(&mut self) -> Result<Option<String>, &'static str> {
        while let Some(stage) = self.stages.pop_front() {
            let command = match stage.gate {
                Gate::Success if self.status != 0 => continue,
                Gate::Failure if self.status == 0 => continue,
                Gate::Pipe => {
                    let Some(data) = self.pipe.take() else {
                        continue;
                    };
                    let (path, mut args) = pipe_target(&stage.command)?;
                    args["stdin"] = Value::String(data);
                    format!("exec {}", json!({"path":path, "args":args}))
                }
                _ => stage.command,
            };
            return Ok(Some(command));
        }
        Ok(None)
    }

    pub(crate) fn record(&mut self, command: &str, result: Value) -> Result<(), &'static str> {
        let data = &result["structuredContent"];
        self.stdout_truncated |= data["stdoutTruncated"] == true;
        self.stderr_truncated |= data["stderrTruncated"] == true;
        let failed = result["isError"] == true;
        self.status = if failed {
            data["exitCode"].as_i64().filter(|&n| n != 0).unwrap_or(1)
        } else {
            0
        };
        let verb = split(command).0;
        let mut out = String::new();
        if let Some(text) = data["stdout"].as_str() {
            out.push_str(text);
            self.stderr
                .push_str(data["stderr"].as_str().unwrap_or_default());
        } else if (failed || verb != "cd")
            && let Some(parts) = result["content"].as_array()
        {
            for text in parts.iter().filter_map(|part| part["text"].as_str()) {
                if failed {
                    self.stderr.push_str(text);
                    self.stderr.push('\n');
                } else {
                    out.push_str(text);
                }
            }
        }
        // One JSON record per line. Preserve file contents and process stdout exactly.
        if !out.is_empty() && !matches!(verb, "read" | "exec") {
            out.push('\n');
        }
        if out.len() > MAX_TEXT || self.stderr.len() > MAX_TEXT {
            return Err("mounted command output exceeds 256 KiB per stream");
        }
        if self.stages.front().is_some_and(|s| s.gate == Gate::Pipe) {
            // Do not run a downstream operation on denied or missing input.
            if !failed {
                self.pipe = Some(out);
            }
        } else {
            self.stdout.push_str(&out);
            if self.stdout.len() > MAX_TEXT {
                return Err("mounted command output exceeds 256 KiB per stream");
            }
        }
        Ok(())
    }

    pub(crate) fn finish(self) -> Value {
        let Self {
            stdout,
            stderr,
            status,
            stdout_truncated,
            stderr_truncated,
            ..
        } = self;
        let marker = |truncated| {
            if truncated {
                " (truncated to 256 KiB)"
            } else {
                ""
            }
        };
        let mut result = json!({
            "content":[{"type":"text","text":format!("Exit status: {status}\n\nstdout{}:\n{stdout}\n\nstderr{}:\n{stderr}", marker(stdout_truncated), marker(stderr_truncated))}],
            "structuredContent":{"stdout":stdout,"stderr":stderr,"exitCode":status},
            "isError":status != 0
        });
        if stdout_truncated {
            result["structuredContent"]["stdoutTruncated"] = json!(true);
        }
        if stderr_truncated {
            result["structuredContent"]["stderrTruncated"] = json!(true);
        }
        result
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_declares_effects_of_mounted_commands() {
        let hints = &tool()["annotations"];
        assert_eq!(hints["readOnlyHint"], false);
        assert_eq!(hints["destructiveHint"], true);
        assert_eq!(hints["openWorldHint"], true);
    }

    #[test]
    fn scripts_are_one_literal_argument_even_with_resume() {
        let body = "name='a && b'; cat <<'EOF'\n$HOME | $(echo hello)\nEOF\n";
        let args = json!({"command":body, "interpreter":"/path with spaces/sh"});
        let exec = tool_command(&args).unwrap();
        assert!(Program::parse(&exec).unwrap().is_none());
        let (path, arguments) = execution_arguments(split(&exec).1).unwrap();
        assert_eq!(path, "/path with spaces/sh");
        assert_eq!(arguments, json!({"args":["-c", body]}));
        assert_eq!(
            expand(&format!("resume ctx exec /sh -- {body}")),
            format!("resume ctx {}", script("/sh", body))
        );
        assert!(tool_command(&json!({"command":"pwd","interpreter":""})).is_err());
        assert!(tool_command(&json!({"command":"cat","interpreter":"/sh","file":{}})).is_err());
    }

    #[test]
    fn legacy_json_remains_opaque_in_a_list() {
        let text = "a; b && c || d | exec /test \" \\ \n";
        let exec = format!(
            "exec /tool\n{}",
            serde_json::to_string_pretty(&json!({"nested":[{"data":text}]})).unwrap()
        );
        let read = r#"read {"path":"/a; b | c"}"#;
        assert!(Program::parse(&exec).unwrap().is_none());
        assert!(Program::parse(read).unwrap().is_none());
        let mut list = Program::parse(&format!("{exec}&&{read}\npwd;"))
            .unwrap()
            .unwrap();
        assert_eq!(list.next_command().unwrap().unwrap(), exec);
        assert_eq!(list.next_command().unwrap().unwrap(), read);
        assert_eq!(list.next_command().unwrap().as_deref(), Some("pwd"));
        assert!(list.next_command().unwrap().is_none());
    }

    #[test]
    fn short_circuit_skips_a_whole_pipe_and_preserves_stderr() {
        let mut list =
            Program::parse("read /a && read /skip | exec /skip || read /b | exec /tool && pwd")
                .unwrap()
                .unwrap();
        assert_eq!(list.next_command().unwrap().as_deref(), Some("read /a"));
        list.record(
            "read /a",
            json!({"isError":true,"content":[{"type":"text","text":"missing"}]}),
        )
        .unwrap();
        assert_eq!(list.next_command().unwrap().as_deref(), Some("read /b"));
        let data = "a\n$(echo nope); | \" && \0";
        list.record("read /b", json!({"content":[{"type":"text","text":data}]}))
            .unwrap();
        let pipe = list.next_command().unwrap().unwrap();
        assert_eq!(
            execution_arguments(split(&pipe).1).unwrap(),
            ("/tool".into(), json!({"stdin":data}))
        );
        list.record(&pipe, json!({"isError":true,"structuredContent":{"stdout":"out","stderr":"err","exitCode":7}})).unwrap();
        assert!(list.next_command().unwrap().is_none());
        assert_eq!(
            list.finish()["structuredContent"],
            json!({"stdout":"out","stderr":"missing\nerr","exitCode":7})
        );
    }

    #[test]
    fn reject_invalid_lists_before_any_operation_runs() {
        for input in [
            "pwd | read /a",
            "ls &&",
            "pwd || || pwd",
            "pwd | exec /x {\"stdin\":\"fixed\"}",
            "pwd ; chroot /",
            "pwd\nresume other ls",
            "pwd && transfer list",
            "ls; net list",
            "pwd; exec /a {bad json}",
            "pwd; exec /tool []",
        ] {
            assert!(Program::parse(input).is_err(), "{input}");
        }
        assert!(Program::parse(&"pwd;".repeat(MAX_STAGES + 1)).is_err());
        let mut list = Program::parse("read /a | exec /b").unwrap().unwrap();
        list.next_command().unwrap();
        assert!(
            list.record(
                "read /a",
                json!({"content":[{"text":"a".repeat(MAX_TEXT+1)}]})
            )
            .is_err()
        );
    }
}
