//! Compose mounted operations. Only an explicitly selected executable interprets
//! a script. The receiver never evaluates command text or interpolates pipe data.
use std::{borrow::Cow, collections::VecDeque, time::Duration};

use serde_json::{Value, json};

pub(crate) const HELP: &str = "\
Chain commands with &&, ||, ; or newlines. Pipe text with | exec PATH -- SCRIPT.
Quote paths containing spaces or operators (\"/a;b\" or '/a b'; no $ expansion) or use JSON.
Run help files, help ssh, or help share for detailed syntax.";

pub(crate) const HELP_FILES: &str = "\
File reading, writing, editing, and batching:
  ls [-la] [PATH]                     List files/directories
  stat PATH                           Show metadata and octal mode
  cat PATH | read PATH                Read text file
  read {\"path\":\"...\",\"encoding\":\"base64\",\"offset\":0,\"limit\":262144}   Ranged/binary read
  write {\"path\":\"...\",\"text\":\"...\"}  Atomically replace an existing file (or base64)
  create {\"path\":\"...\",\"text\":\"...\"} Atomically create a new file (optional octal mode)
  append {\"path\":\"...\",\"text\":\"...\"} Append text/base64 to a file
  edit {\"path\":\"...\",\"old_text\":\"...\",\"new_text\":\"...\"}   Replace one exact match
  mkdir [-p] PATH                     Create a directory inside a writable mount
  mv FROM TO | mv {\"path\":\"...\",\"to\":\"...\"}   Rename or move within a mount
  rm [-rf] PATH | rm {\"path\":\"...\",\"recursive\":false}   Delete inside a writable mount
  touch PATH                          Create an empty file if it does not exist
  batch {\"commands\":[\"stat /a\",\"read /a\"]}   Ordered file ops (1..16), stop on failure
  Chain with &&, ||, ; or newlines. Pipe with | exec PATH -- SCRIPT.";

pub(crate) const HELP_SSH: &str = "\
SSH-style remote execution, file copy, and port forwarding:
  ssh HOST CMD...                     Run CMD on HOST (auto-selects bash/sh/pwsh/cmd)
  ssh [-s SHELL] HOST -- SCRIPT       Run multi-command/multiline SCRIPT verbatim
  ssh OWNER@HOST CMD...               Run CMD on another user's device (also OWNER/HOST)
  ssh -L [BIND:]LPORT:RHOST:RPORT [-H SRC] VIA [--ttl 600]   TCP port forward (maps to net forward)
  ssh -D [BIND:]LPORT [-H SRC] VIA [--ttl 300]               SOCKS5 proxy (maps to net open)
  scp [-f] SRC DST                    Copy file between devices (-f overwrites)
  cp [-f] SRC DST                     Alias for scp
    Path shorthand: HOST:/mount/file, OWNER@HOST:/mount/file, or /_users/OWNER/HOST/mount/file
  transfer list | status ID | resume ID | cancel ID          Manage background transfers
  exec PATH [JSON] | exec PATH -- SCRIPT                     Low-level executable invocation
  A shell tool call with interpreter=PATH passes command verbatim as SCRIPT.";

pub(crate) fn help_topic(topic: &str) -> Option<&'static str> {
    match topic.trim().to_ascii_lowercase().as_str() {
        "files" | "file" | "fs" | "batch" => Some(HELP_FILES),
        "ssh" | "scp" | "cp" | "exec" | "transfer" => Some(HELP_SSH),
        _ => None,
    }
}

pub(crate) fn is_help_flag(input: &str) -> bool {
    matches!(input.trim(), "-h" | "--help")
}

/// Parse `ls` arguments, ignoring common POSIX display flags like `-l`, `-a`, `-la`, `-lh`.
pub(crate) fn parse_ls_arg(input: &str) -> Result<String, &'static str> {
    let mut rest = input.trim();
    if rest.is_empty() || rest.starts_with('{') {
        return Ok(rest.to_owned());
    }
    while rest.starts_with('-') {
        let (flag, tail) = split_token(rest)?;
        if flag == "--" {
            rest = tail;
            break;
        }
        if flag.len() > 1
            && flag.starts_with('-')
            && !flag.starts_with("--")
            && flag[1..].bytes().all(|b| {
                matches!(
                    b,
                    b'l' | b'a' | b'A' | b'h' | b'F' | b'1' | b't' | b'r' | b'S'
                )
            })
        {
            rest = tail;
            continue;
        }
        return Err("usage: ls [-la] [PATH]");
    }
    if rest.is_empty() {
        return Ok(String::new());
    }
    Ok(unquote_path(rest)?.into_owned())
}

/// Parse `mkdir [-p] PATH` or JSON `{"path":"..."}`. Returns `(path, parents)`.
pub(crate) fn parse_mkdir_arg(input: &str) -> Result<(String, bool), &'static str> {
    let mut rest = input.trim();
    if rest.starts_with('{') {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct MkdirJson {
            path: String,
            #[serde(default)]
            parents: bool,
        }
        let parsed: MkdirJson =
            serde_json::from_str(rest).map_err(|_| "invalid JSON arguments for mkdir")?;
        return Ok((parsed.path, parsed.parents));
    }
    let mut parents = false;
    while rest.starts_with('-') {
        let (flag, tail) = split_token(rest)?;
        match flag {
            "-p" | "--parents" => parents = true,
            "--" => {
                rest = tail;
                break;
            }
            _ => return Err("usage: mkdir [-p] PATH"),
        }
        rest = tail;
    }
    if rest.is_empty() {
        return Err("usage: mkdir [-p] PATH");
    }
    Ok((unquote_path(rest)?.into_owned(), parents))
}

/// Parse `mv FROM TO` or JSON `{"path":"...","to":"..."}`.
pub(crate) fn parse_mv_args(input: &str) -> Result<(String, String), &'static str> {
    let input = input.trim();
    if input.starts_with('{') {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct MvJson {
            path: String,
            to: String,
        }
        let parsed: MvJson =
            serde_json::from_str(input).map_err(|_| r#"mv requires {"path":"...","to":"..."}"#)?;
        return Ok((parsed.path, parsed.to));
    }
    let (raw_from, rest) = split_token(input)?;
    if rest.is_empty() {
        return Err("usage: mv FROM TO");
    }
    let (raw_to, trailing) = split_token(rest)?;
    if !trailing.is_empty() {
        return Err("usage: mv FROM TO");
    }
    Ok((
        unquote_path(raw_from)?.into_owned(),
        unquote_path(raw_to)?.into_owned(),
    ))
}

/// Parse `rm [-r|-R|-f|-rf|-fr] PATH` or JSON `{"path":"...","recursive":false}`.
/// Returns `(path, recursive, force)`.
pub(crate) fn parse_rm_args(input: &str) -> Result<(String, bool, bool), &'static str> {
    let mut rest = input.trim();
    if rest.starts_with('{') {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct RmJson {
            path: String,
            #[serde(default)]
            recursive: bool,
            #[serde(default)]
            force: bool,
        }
        let parsed: RmJson =
            serde_json::from_str(rest).map_err(|_| "invalid JSON arguments for rm")?;
        return Ok((parsed.path, parsed.recursive, parsed.force));
    }
    let mut recursive = false;
    let mut force = false;
    while rest.starts_with('-') {
        let (flag, tail) = split_token(rest)?;
        match flag {
            "-r" | "-R" | "--recursive" => recursive = true,
            "-f" | "--force" => force = true,
            "-rf" | "-fr" | "-Rf" | "-fR" => {
                recursive = true;
                force = true;
            }
            "--" => {
                rest = tail;
                break;
            }
            _ => return Err("usage: rm [-rf] PATH"),
        }
        rest = tail;
    }
    if rest.is_empty() {
        return Err("usage: rm [-rf] PATH");
    }
    Ok((unquote_path(rest)?.into_owned(), recursive, force))
}

/// Parse `chmod MODE PATH` or JSON `{"path":"...","mode":"0750"}`.
pub(crate) fn parse_chmod_args(input: &str) -> Result<Value, &'static str> {
    let input = input.trim();
    if input.starts_with('{') {
        let value: Value =
            serde_json::from_str(input).map_err(|_| "provide JSON action arguments")?;
        return Ok(value);
    }
    let (raw_mode, rest) = split_token(input)?;
    if rest.is_empty() {
        return Err("usage: chmod MODE PATH (e.g. chmod 0750 /docs)");
    }
    let mode_raw = unquote_path(raw_mode)?;
    let mode = if mode_raw.len() == 3 && mode_raw.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
        format!("0{mode_raw}")
    } else if mode_raw.len() == 4 && mode_raw.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
        mode_raw.into_owned()
    } else {
        return Err("mode must be an octal string such as 0750 or 750");
    };
    let path = unquote_path(rest)?.into_owned();
    if path.is_empty() {
        return Err("usage: chmod MODE PATH (e.g. chmod 0750 /docs)");
    }
    Ok(json!({"kind": "permissions", "path": path, "mode": mode}))
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SshAction {
    Help,
    Net(String),
    Exec {
        owner: Option<String>,
        device: Option<String>,
        raw_path: Option<String>,
        shell: Option<String>,
        script: String,
    },
}

fn parse_forward_spec(spec: &str) -> Result<(String, String), &'static str> {
    // [bind_addr:]local_port:target_host:target_port
    let parts: Vec<&str> = spec.split(':').collect();
    match parts.as_slice() {
        [lport, thost, tport] if !lport.is_empty() && !thost.is_empty() && !tport.is_empty() => {
            Ok((format!("127.0.0.1:{lport}"), format!("{thost}:{tport}")))
        }
        [bind, lport, thost, tport]
            if !bind.is_empty() && !lport.is_empty() && !thost.is_empty() && !tport.is_empty() =>
        {
            Ok((format!("{bind}:{lport}"), format!("{thost}:{tport}")))
        }
        _ => Err("usage: ssh -L [BIND:]LOCAL_PORT:TARGET_HOST:TARGET_PORT [-H SOURCE] VIA"),
    }
}

fn parse_socks_spec(spec: &str) -> Result<String, &'static str> {
    if let Some((bind, port)) = spec.split_once(':') {
        if bind.is_empty() || port.is_empty() {
            return Err("usage: ssh -D [BIND:]LOCAL_PORT [-H SOURCE] VIA");
        }
        Ok(format!("{bind}:{port}"))
    } else if !spec.is_empty() && spec.bytes().all(|b| b.is_ascii_digit()) {
        Ok(format!("127.0.0.1:{spec}"))
    } else {
        Err("usage: ssh -D [BIND:]LOCAL_PORT [-H SOURCE] VIA")
    }
}

/// Parse SSH-style invocation:
/// - `ssh [-s SHELL] HOST [--] COMMAND...`
/// - `ssh -L [BIND:]LPORT:RHOST:RPORT [-H SRC] VIA [--ttl N]`
/// - `ssh -D [BIND:]LPORT [-H SRC] VIA [--ttl N]`
pub(crate) fn parse_ssh(input: &str) -> Result<SshAction, &'static str> {
    let mut rest = input.trim_start();
    if rest.is_empty() || is_help_flag(rest) {
        return Ok(SshAction::Help);
    }
    let mut shell: Option<String> = None;
    let mut forward: Option<(String, String)> = None;
    let mut socks: Option<String> = None;
    let mut source_host: Option<String> = None;
    let mut ttl: Option<String> = None;

    while rest.starts_with('-') {
        let (flag, tail) = split_token(rest)?;
        match flag {
            "-h" | "--help" => return Ok(SshAction::Help),
            "-N" | "-T" | "-t" | "-q" | "-n" | "-f" => {
                rest = tail;
            }
            "-s" | "--shell" => {
                let (val, next) = split_token(tail)?;
                if val.is_empty() {
                    return Err("ssh -s requires a shell name (e.g. bash, sh, pwsh, cmd)");
                }
                shell = Some(unquote_path(val)?.into_owned());
                rest = next;
            }
            "-L" => {
                let (val, next) = split_token(tail)?;
                forward = Some(parse_forward_spec(&unquote_path(val)?)?);
                rest = next;
            }
            "-D" => {
                let (val, next) = split_token(tail)?;
                socks = Some(parse_socks_spec(&unquote_path(val)?)?);
                rest = next;
            }
            "-H" | "--host" | "--from" | "-J" => {
                let (val, next) = split_token(tail)?;
                if val.is_empty() {
                    return Err("ssh -H requires a source device name");
                }
                source_host = Some(unquote_path(val)?.into_owned());
                rest = next;
            }
            "--ttl" => {
                let (val, next) = split_token(tail)?;
                if val.is_empty() {
                    return Err("ssh --ttl requires seconds");
                }
                ttl = Some(unquote_path(val)?.into_owned());
                rest = next;
            }
            "-o" => {
                // Ignore common SSH option pairs like `-o StrictHostKeyChecking=no`
                let (_, next) = split_token(tail)?;
                rest = next;
            }
            "--" => {
                rest = tail;
                break;
            }
            _ => return Err("unknown ssh option; run ssh --help"),
        }
    }

    if forward.is_some() && socks.is_some() {
        return Err("cannot combine -L and -D in one ssh call");
    }

    if let Some((listen, target)) = forward {
        let (raw_via, trailing) = split_token(rest)?;
        let via = unquote_path(raw_via)?;
        if via.is_empty() {
            return Err("usage: ssh -L [BIND:]LOCAL_PORT:TARGET_HOST:TARGET_PORT [-H SOURCE] VIA");
        }
        if !trailing.is_empty() {
            return Err("unexpected arguments after VIA in ssh -L; place options before VIA");
        }
        let mut cmd = String::from("forward");
        if let Some(src) = source_host {
            cmd.push_str(&format!(" --host {src}"));
        }
        cmd.push_str(&format!(" --via {via} --listen {listen} --target {target}"));
        if let Some(t) = ttl {
            cmd.push_str(&format!(" --ttl {t}"));
        }
        return Ok(SshAction::Net(cmd));
    }

    if let Some(listen) = socks {
        let (raw_via, trailing) = split_token(rest)?;
        let via = unquote_path(raw_via)?;
        if via.is_empty() {
            return Err("usage: ssh -D [BIND:]LOCAL_PORT [-H SOURCE] VIA");
        }
        if !trailing.is_empty() {
            return Err("unexpected arguments after VIA in ssh -D; place options before VIA");
        }
        let mut cmd = String::from("open");
        if let Some(src) = source_host {
            cmd.push_str(&format!(" --host {src}"));
        }
        cmd.push_str(&format!(" --via {via} --listen {listen} --mode socks5"));
        if let Some(t) = ttl {
            cmd.push_str(&format!(" --ttl {t}"));
        }
        return Ok(SshAction::Net(cmd));
    }

    let (raw_target, cmd_tail) = split_token(rest)?;
    if raw_target.is_empty() {
        return Ok(SshAction::Help);
    }
    let target = unquote_path(raw_target)?.into_owned();
    let script_raw = if let Some(after) = cmd_tail.strip_prefix("--") {
        if after.is_empty() {
            ""
        } else if after.starts_with(char::is_whitespace) {
            after.trim_start()
        } else {
            cmd_tail
        }
    } else {
        cmd_tail
    };
    if script_raw.trim().is_empty() {
        return Err("ssh requires a command (non-interactive shell); e.g. ssh light uname -a");
    }
    let script = if !cmd_tail.starts_with("--")
        && script_raw.starts_with(['\'', '\"'])
        && unquote_path(script_raw).is_ok()
    {
        unquote_path(script_raw)?.into_owned()
    } else {
        script_raw.to_owned()
    };

    if target.starts_with('/') {
        return Ok(SshAction::Exec {
            owner: None,
            device: None,
            raw_path: Some(target),
            shell,
            script,
        });
    }
    if let Some((owner, device)) = target.split_once('@').or_else(|| target.split_once('/')) {
        if owner.is_empty() || device.is_empty() || device.contains('/') {
            return Err("invalid ssh target; use HOST, OWNER@HOST, or OWNER/HOST");
        }
        return Ok(SshAction::Exec {
            owner: Some(owner.to_owned()),
            device: Some(device.to_owned()),
            raw_path: None,
            shell,
            script,
        });
    }
    Ok(SshAction::Exec {
        owner: None,
        device: Some(target),
        raw_path: None,
        shell,
        script,
    })
}

pub(crate) fn tool() -> Value {
    json!({
        "name":"shell",
        // A mounted interpreter can change files and contact external services.
        "annotations":{"readOnlyHint":false,"destructiveHint":true,"openWorldHint":true},
        "description":"Operate authorized devices and mounts using standard SSH/POSIX commands: ssh HOST CMD, scp/cp SRC DST, ls, cat, stat, mkdir, mv, rm, touch, chmod, cd, pwd, whoami, net, agent. Chain with &&, ||, ; or | exec. Run help or help <files|ssh|share>.",
        "inputSchema":{
            "type":"object",
            "properties":{
                "command":{"type":"string","description":"Mounted operations, or a complete script when interpreter is set."},
                "interpreter":{"type":"string","minLength":1,"description":"Mounted executable path, e.g. /_users/OWNER/DEVICE/bash. Runs command unchanged with -c on that device."}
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

fn quote_end(input: &str) -> Result<usize, &'static str> {
    let mut chars = input.char_indices();
    let (_, quote) = chars.next().ok_or("unclosed quote")?;
    let mut escaped = false;
    for (idx, ch) in chars {
        if quote == '"' {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
                continue;
            }
        }
        if ch == quote {
            return Ok(idx + ch.len_utf8());
        }
    }
    Err("unclosed quote")
}

/// Remove a single pair of shell quotes without performing variable or command expansion.
pub(crate) fn unquote_path(input: &str) -> Result<Cow<'_, str>, &'static str> {
    let input = input.trim();
    let Some(quote) = input.chars().next().filter(|c| matches!(c, '\'' | '"')) else {
        return Ok(Cow::Borrowed(input));
    };
    let end = quote_end(input)?;
    if !input[end..].is_empty() {
        return Err("unexpected trailing text after quoted path");
    }
    let inner = &input[quote.len_utf8()..end - quote.len_utf8()];
    if quote == '\'' {
        return Ok(Cow::Borrowed(inner));
    }
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some(next @ ('"' | '\\')) => out.push(next),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    Ok(Cow::Owned(out))
}

pub(crate) fn split_token(input: &str) -> Result<(&str, &str), &'static str> {
    let input = input.trim_start();
    if input.starts_with(['\'', '"']) {
        let end = quote_end(input)?;
        if let Some(ch) = input[end..].chars().next()
            && !ch.is_whitespace()
        {
            return Err("unexpected trailing text after quoted path");
        }
        return Ok((&input[..end], input[end..].trim_start()));
    }
    Ok(split(input))
}

/// Format literal echo arguments without variable or command expansion.
pub(crate) fn echo_text(input: &str) -> Result<String, &'static str> {
    let mut rest = input.trim_start();
    let mut newline = true;
    let mut parts = Vec::new();
    let mut first = true;
    while !rest.is_empty() {
        let (raw, tail) = split_token(rest)?;
        if first && raw == "-n" {
            newline = false;
        } else {
            parts.push(unquote_path(raw)?.into_owned());
        }
        first = false;
        rest = tail;
    }
    let mut out = parts.join(" ");
    if newline {
        out.push('\n');
    }
    Ok(out)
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
    let (raw_path, rest) = split_token(tail).ok()?;
    let path = if raw_path.starts_with(['\'', '"']) {
        unquote_path(raw_path).ok()?
    } else {
        if raw_path.contains([';', '|', '&']) {
            return None;
        }
        Cow::Borrowed(raw_path)
    };
    let text = rest.strip_prefix("--")?.strip_prefix(char::is_whitespace)?;
    Some(script(&path, text))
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
    batch: Option<Batch>,
}

const BATCH_ITEMS: usize = 16;
const BATCH_BYTES: usize = 256 * 1024;
const BATCH_RECEIPTS: usize = BATCH_BYTES - 16 * 1024;
const BATCH_TIME: Duration = Duration::from_secs(30);

struct Batch {
    total: usize,
    results: Vec<Value>,
    bytes: usize,
    stopped: Option<&'static str>,
    deadline: tokio::time::Instant,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct BatchInput {
    commands: Vec<String>,
}

/// Unlike Value, this rejects duplicate JSON keys before routing the path.
struct StageFields(serde_json::Map<String, Value>);

impl<'de> serde::Deserialize<'de> for StageFields {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = StageFields;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a unique-key operation argument object")
            }
            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                mut input: M,
            ) -> Result<Self::Value, M::Error> {
                let mut fields = serde_json::Map::new();
                while let Some((key, value)) = input.next_entry::<String, Value>()? {
                    if fields.insert(key, value).is_some() {
                        return Err(serde::de::Error::custom("duplicate batch operation field"));
                    }
                }
                Ok(StageFields(fields))
            }
        }
        deserializer.deserialize_map(Visitor)
    }
}

fn batch_stage(command: &str) -> Result<(), &'static str> {
    let (verb, arg) = split(command.trim_start());
    if !matches!(
        verb,
        "ls" | "stat" | "read" | "write" | "create" | "edit" | "append"
    ) || arg.is_empty()
    {
        return Err(
            "batch supports only ls, stat, read, write, create, edit and append with absolute paths",
        );
    }
    let path = if arg.starts_with('{') {
        let StageFields(args) = serde_json::from_str(arg)
            .map_err(|_| "invalid or duplicate batch operation JSON fields")?;
        let allowed: &[&str] = match verb {
            "ls" | "stat" => &["path"],
            "read" => &["path", "encoding", "offset", "limit"],
            "create" => &["path", "text", "base64", "mode"],
            "write" | "append" => &["path", "text", "base64"],
            "edit" => &["path", "old_text", "new_text"],
            _ => unreachable!(),
        };
        if args.keys().any(|key| !allowed.contains(&key.as_str())) {
            return Err("unsupported batch operation field");
        }
        let string = |key: &str| args.get(key).is_some_and(Value::is_string);
        if matches!(verb, "create" | "write" | "append")
            && (string("text") == string("base64")
                || args.get("text").is_some_and(|v| !v.is_string())
                || args.get("base64").is_some_and(|v| !v.is_string()))
        {
            return Err("batch writes require exactly one of text or base64");
        }
        if let Some(encoded) = args.get("base64").and_then(Value::as_str)
            && data_encoding::BASE64.decode(encoded.as_bytes()).is_err()
        {
            return Err("invalid batch base64 content");
        }
        if verb == "edit"
            && (!args
                .get("old_text")
                .and_then(Value::as_str)
                .is_some_and(|text| !text.is_empty())
                || !string("new_text"))
        {
            return Err("batch edits require nonempty old_text and new_text");
        }
        if args.get("limit").is_some_and(|value| {
            value.as_u64().is_none_or(|limit| {
                !(1..=crate::config::native::FILE_LIMIT as u64).contains(&limit)
            })
        }) {
            return Err("batch read limit must be between 1 and 262144 bytes");
        }
        if args
            .get("encoding")
            .is_some_and(|v| !matches!(v.as_str(), Some("text" | "base64")))
            || ["offset", "limit"]
                .iter()
                .any(|key| args.get(*key).is_some_and(|v| v.as_u64().is_none()))
            || args.get("mode").is_some_and(|v| {
                v.as_str().is_none_or(|mode| {
                    !(3..=4).contains(&mode.len())
                        || !mode.bytes().all(|b| (b'0'..=b'7').contains(&b))
                        || u16::from_str_radix(mode, 8).is_ok_and(|value| value > 0o777)
                })
            })
        {
            return Err("invalid batch operation argument");
        }
        args.get("path")
            .and_then(Value::as_str)
            .ok_or("batch operation requires a path")?
            .to_owned()
    } else {
        if operator(arg).is_some()
            || arg != arg.trim_end()
            || matches!(verb, "write" | "create" | "edit" | "append")
        {
            return Err("batch requires one operation; writes require JSON arguments");
        }
        arg.to_owned()
    };
    let segments: Vec<&str> = path.split('/').skip(1).collect();
    let reserved_root = match segments.as_slice() {
        ["_users", owner, device, mount, ..] => {
            owner.is_empty()
                || owner.starts_with('_')
                || device.is_empty()
                || device.starts_with('_')
                || device.starts_with('~')
                || mount.starts_with('_')
        }
        ["_users", ..] => true,
        [first, ..] => first.starts_with('_'),
        [] => false,
    };
    if !path.starts_with('/')
        || path.len() > 4096
        || path.chars().any(|c| c.is_control() || c == '\\')
        || reserved_root
        || segments.iter().any(|part| {
            (!part.is_empty() && !crate::config::native::valid_segment(part))
                || matches!(*part, ".." | ".")
        })
    {
        return Err("batch requires valid absolute paths within your own mounted resources");
    }
    Ok(())
}

/// Detect both direct and resumed commands before any shell context can rebase paths.
pub(crate) fn is_batch_command(command: &str) -> bool {
    let (verb, rest) = split(command.trim_start());
    verb == "batch" || (verb == "resume" && split(split(rest).1).0 == "batch")
}

fn approval_required(result: &Value) -> bool {
    result["structuredContent"]["status"] == "human_action_required"
        || result["structuredContent"]["status"] == "approval_required"
        || matches!(
            result["resultType"].as_str(),
            Some("input_required" | "approval_required")
        )
}

const MAX_STAGES: usize = 32;
const MAX_TEXT: usize = 256 * 1024;

fn operator(input: &str) -> Option<usize> {
    let bytes = input.as_bytes();
    let mut i = 0;
    let mut quote: Option<u8> = None;
    let mut escaped = false;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if q == b'"' {
                if escaped {
                    escaped = false;
                    i += 1;
                    continue;
                }
                if b == b'\\' {
                    escaped = true;
                    i += 1;
                    continue;
                }
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'\'' | b'"' => quote = Some(b),
            b';' | b'|' | b'\n' => return Some(i),
            b'&' if bytes.get(i + 1) == Some(&b'&') => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

fn has_ssh_verbatim_script(input: &str) -> bool {
    let (verb, mut rest) = split(input.trim_start());
    if verb != "ssh" {
        return false;
    }
    // Walk tokens until we find TARGET then `-- `
    let mut saw_target = false;
    while !rest.is_empty() {
        let Ok((tok, tail)) = split_token(rest) else {
            return false;
        };
        if !saw_target {
            if matches!(
                tok,
                "-s" | "--shell" | "-L" | "-D" | "-H" | "--host" | "--from" | "-J" | "--ttl" | "-o"
            ) {
                let Ok((_, after_val)) = split_token(tail) else {
                    return false;
                };
                rest = after_val;
                continue;
            }
            if tok.starts_with('-') && tok != "--" {
                rest = tail;
                continue;
            }
            if tok == "--" {
                rest = tail;
                continue;
            }
            saw_target = true;
            rest = tail;
            continue;
        }
        return tok == "--" && !tail.is_empty();
    }
    false
}

fn boundary(input: &str) -> Result<usize, &'static str> {
    if has_ssh_verbatim_script(input) {
        return Ok(input.len());
    }
    let Some(index) = operator(input) else {
        return Ok(input.len());
    };
    // JSON quotes paths and arguments. Consume the entire value, including
    // nested arrays, strings, escaped quotes and formatting newlines.
    let (verb, rest) = split(input);
    let arg = if verb == "exec" && !rest.starts_with('{') {
        split_token(rest).map_or(rest, |(_, tail)| tail)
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
        let (raw_path, data) = split_token(input)?;
        let path = unquote_path(raw_path)?.into_owned();
        let args = if data.is_empty() {
            json!({})
        } else {
            serde_json::from_str(data).map_err(|_| "invalid execution arguments")?
        };
        (path, args)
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
        let (verb, arguments) = split(input.trim());
        if verb == "batch" {
            if arguments.len() > BATCH_BYTES {
                return Err("batch input exceeds 256 KiB");
            }
            let input: BatchInput = serde_json::from_str(arguments)
                .map_err(|_| "batch requires a JSON object containing commands")?;
            if input.commands.is_empty() || input.commands.len() > BATCH_ITEMS {
                return Err("batch requires 1 to 16 operations");
            }
            for command in &input.commands {
                batch_stage(command)?;
            }
            let total = input.commands.len();
            let stages = input
                .commands
                .into_iter()
                .map(|command| Stage {
                    gate: Gate::Always,
                    command,
                })
                .collect();
            return Ok(Some(Self {
                stages,
                batch: Some(Batch {
                    total,
                    results: Vec::new(),
                    bytes: 0,
                    stopped: None,
                    deadline: tokio::time::Instant::now() + BATCH_TIME,
                }),
                ..Self::default()
            }));
        }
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
                    | "cat"
                    | "echo"
                    | "touch"
                    | "cd"
                    | "write"
                    | "create"
                    | "edit"
                    | "append"
                    | "mkdir"
                    | "mv"
                    | "rm"
                    | "exec"
                    | "ssh"
                    | "whoami"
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
            let target = object.as_ref().and_then(|v| v["to"].as_str());
            path == "/_users"
                || path.starts_with("/_users/")
                || target.is_some_and(|p| p.starts_with("/_users/"))
                || (decorate_root && verb == "ls" && matches!(path, "/" | ""))
        })
    }

    pub(crate) fn changes_directory(&self) -> bool {
        self.stages
            .iter()
            .any(|stage| split(&stage.command).0 == "cd")
    }

    pub(crate) fn next_command(&mut self) -> Result<Option<String>, &'static str> {
        if let Some(batch) = &mut self.batch {
            if batch.stopped.is_some() {
                return Ok(None);
            }
            if !self.stages.is_empty() && tokio::time::Instant::now() >= batch.deadline {
                batch.stopped = Some("deadline");
                self.status = 1;
                return Ok(None);
            }
        }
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
        if let Some(batch) = &mut self.batch {
            let failure = result["isError"] == true
                || result["structuredContent"]["exitCode"]
                    .as_i64()
                    .is_some_and(|code| code != 0);
            let approval = approval_required(&result);
            let timed_out = result["structuredContent"]["status"] == "batch_stage_timeout";
            let receipt = json!({"index":batch.results.len(), "result":result});
            let bytes = receipt.to_string().len();
            // Retain all earlier receipts and mark the last operation's output
            // unavailable; do not silently execute the remaining stages.
            if batch.bytes.saturating_add(bytes) > BATCH_RECEIPTS {
                batch.results.push(json!({"index":batch.results.len(),"result":{"isError":true,"structuredContent":{"status":"output_limit","upstream_reported_error":failure,"approval_required":approval,"operation_outcome":"receipt_omitted_inspect_before_retry"}}}));
                batch.stopped = Some("output_limit");
                self.status = 1;
            } else {
                batch.results.push(receipt);
                batch.bytes += bytes;
                if failure || approval || timed_out {
                    batch.stopped = Some(if timed_out {
                        "deadline"
                    } else if approval {
                        "approval_required"
                    } else {
                        "operation_failed"
                    });
                    self.status = 1;
                }
            }
            return Ok(());
        }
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
        if !out.is_empty() && !matches!(verb, "read" | "cat" | "echo" | "exec") {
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

    pub(crate) fn is_batch(&self) -> bool {
        self.batch.is_some()
    }

    pub(crate) fn deadline(&self) -> Option<tokio::time::Instant> {
        self.batch.as_ref().map(|batch| batch.deadline)
    }

    pub(crate) async fn await_stage<T>(
        &self,
        operation: impl std::future::Future<Output = T>,
    ) -> Result<T, tokio::time::error::Elapsed> {
        match self.deadline() {
            Some(deadline) => tokio::time::timeout_at(deadline, operation).await,
            None => Ok(operation.await),
        }
    }

    pub(crate) fn unknown_outcome(message: &str) -> Value {
        json!({"isError":true,"structuredContent":{"status":"invalid_upstream_receipt","operation_outcome":"unknown_inspect_before_retry"},"content":[{"type":"text","text":message}]})
    }

    pub(crate) fn stage_timeout() -> Value {
        json!({"isError":true,"structuredContent":{"status":"batch_stage_timeout","operation_outcome":"unknown_inspect_before_retry"},"content":[{"type":"text","text":"Batch deadline expired during operation; inspect the outcome before retrying."}]})
    }

    pub(crate) fn finish(self) -> Value {
        if let Some(batch) = self.batch {
            let completed = batch.results.len();
            let info = json!({"kind":"batch","total":batch.total,"attempted":completed,"remaining":batch.total-completed,"stop_reason":batch.stopped,"results":batch.results});
            return json!({"isError":self.status != 0, "structuredContent":info,"content":[{"type":"text","text":info.to_string()}]});
        }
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
    fn batch_rejects_invalid_or_unbounded_requests_before_dispatch() {
        for commands in [
            vec![],
            vec!["stat /a", "batch {\"commands\":[]}"],
            vec!["read /a; write /b"],
            vec!["read /_users/other"],
            vec!["read /x/../_shared"],
            vec!["read relative"],
            vec!["exec /a {}"],
            vec!["write {bad json}"],
            vec!["ls /a"; BATCH_ITEMS + 1],
        ] {
            let input = format!("batch {}", json!({"commands":commands}));
            assert!(Program::parse(&input).is_err(), "{input}");
        }
        assert!(
            Program::parse(&format!(
                "batch {}",
                json!({"commands":["x".repeat(BATCH_BYTES)]})
            ))
            .is_err()
        );
        assert!(Program::parse("batch {\"commands\":[\"ls /a\"],\"extra\":true}").is_err());
    }

    #[test]
    fn batch_preflights_every_path_and_unique_argument_set() {
        for invalid in [
            "read /bad\0path".to_owned(),
            "read /bad\\path".to_owned(),
            "read /bad\n".to_owned(),
            format!("stat /{}", "a".repeat(4096)),
            r#"read {"path":"/bad\u0000path"}"#.to_owned(),
            r#"read {"path":"/ok","path":"/other"}"#.to_owned(),
            r#"stat {"path":"/ok","source":"/other"}"#.to_owned(),
            r#"write {"path":"/ok","text":"one","base64":"YQ=="}"#.to_owned(),
            "read /_users/me/device/_skills/ssmcp/SKILL.md".to_owned(),
            r#"write {"path":"/ok","base64":"not valid *"}"#.to_owned(),
            r#"read {"path":"/ok","limit":0}"#.to_owned(),
            format!(
                r#"read {{"path":"/ok","limit":{}}}"#,
                crate::config::native::FILE_LIMIT + 1
            ),
            r#"edit {"path":"/ok","old_text":"","new_text":"new"}"#.to_owned(),
            "read /ok:bad".to_owned(),
            "read /docs/.ssmcp-edit-temporary".to_owned(),
        ] {
            let input = format!(
                "batch {}",
                json!({"commands":[r#"write {"path":"/first","text":"must not run"}"#, &invalid]})
            );
            assert!(Program::parse(&input).is_err(), "{invalid}");
        }
        let valid = format!(
            "batch {}",
            json!({"commands":[
                r#"write {"path":"/ok","base64":"YQ=="}"#,
                r#"read {"path":"/ok","limit":1}"#,
                r#"read {"path":"/ok","limit":262144}"#,
                r#"edit {"path":"/ok","old_text":"old","new_text":""}"#
            ]})
        );
        assert!(Program::parse(&valid).is_ok());
        assert!(is_batch_command("resume old batch {}"));
        assert!(!is_batch_command("resume old read /"));
    }

    #[test]
    fn batch_retains_individual_receipts_and_stops_on_first_error_or_approval() {
        for denied in [
            json!({"isError":true,"structuredContent":{"reason":"Permission denied"}}),
            json!({"structuredContent":{"status":"human_action_required","url":"https://example.invalid/"}}),
            Program::stage_timeout(),
        ] {
            let mut batch = Program::parse(r#"batch {"commands":["stat /_users/me/a/docs","read /_users/me/b/note","stat /_users/me/b/skip"]}"#).unwrap().unwrap();
            assert!(batch.needs_relay());
            let first = batch.next_command().unwrap().unwrap();
            assert_eq!(first, "stat /_users/me/a/docs");
            batch
                .record(&first, json!({"structuredContent":{"kind":"directory"}}))
                .unwrap();
            let second = batch.next_command().unwrap().unwrap();
            batch.record(&second, denied.clone()).unwrap();
            assert!(batch.next_command().unwrap().is_none());
            let result = batch.finish();
            assert_eq!(result["isError"], true);
            assert_eq!(result["structuredContent"]["attempted"], 2);
            assert_eq!(result["structuredContent"]["remaining"], 1);
            assert_eq!(result["structuredContent"]["results"][1]["result"], denied);
        }
    }

    #[tokio::test]
    async fn actual_deadline_drops_pending_receipt_and_stops() {
        let mut batch = Program::parse(r#"batch {"commands":["stat /a","write {\"path\":\"/b\",\"text\":\"new\"}","read /c"]}"#).unwrap().unwrap();
        let first = batch.next_command().unwrap().unwrap();
        batch
            .record(&first, json!({"structuredContent":{"size":1}}))
            .unwrap();
        let second = batch.next_command().unwrap().unwrap();
        batch.batch.as_mut().unwrap().deadline =
            tokio::time::Instant::now() + Duration::from_millis(5);
        assert!(
            batch
                .await_stage(std::future::pending::<Value>())
                .await
                .is_err()
        );
        batch.record(&second, Program::stage_timeout()).unwrap();
        assert!(batch.next_command().unwrap().is_none());
        let data = batch.finish()["structuredContent"].clone();
        assert_eq!(data["attempted"], 2);
        assert_eq!(data["remaining"], 1);
        assert_eq!(
            data["results"][1]["result"]["structuredContent"]["operation_outcome"],
            "unknown_inspect_before_retry"
        );
    }

    #[test]
    fn batch_expired_before_stage_leaves_remaining_operations_unattempted() {
        let mut batch = Program::parse(r#"batch {"commands":["stat /a","read /b"]}"#)
            .unwrap()
            .unwrap();
        batch.batch.as_mut().unwrap().deadline = tokio::time::Instant::now();
        assert!(batch.next_command().unwrap().is_none());
        let result = batch.finish();
        assert_eq!(result["isError"], true);
        assert_eq!(result["structuredContent"]["stop_reason"], "deadline");
        assert_eq!(result["structuredContent"]["attempted"], 0);
        assert_eq!(result["structuredContent"]["remaining"], 2);
    }

    #[test]
    fn batch_output_bound_stops_and_records_prior_receipts() {
        let mut batch = Program::parse(r#"batch {"commands":["stat /a","read /b","read /c"]}"#)
            .unwrap()
            .unwrap();
        let first = batch.next_command().unwrap().unwrap();
        batch
            .record(&first, json!({"structuredContent":{"size":42}}))
            .unwrap();
        let second = batch.next_command().unwrap().unwrap();
        batch
            .record(
                &second,
                json!({"structuredContent":{"text":"x".repeat(BATCH_BYTES)}}),
            )
            .unwrap();
        assert!(batch.next_command().unwrap().is_none());
        let result = batch.finish();
        assert_eq!(result["structuredContent"]["stop_reason"], "output_limit");
        assert_eq!(
            result["structuredContent"]["results"][0]["result"]["structuredContent"]["size"],
            42
        );
        assert_eq!(result["structuredContent"]["remaining"], 1);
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

    #[test]
    fn compound_operations_support_mkdir_mv_and_rm() {
        let mut program = Program::parse(
            r#"mkdir /transfers/a && mkdir /transfers/a/sub && mv {"path":"/transfers/a/x","to":"/transfers/a/sub/y"} ; rm {"path":"/transfers/a","recursive":true}"#,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            program.next_command().unwrap().as_deref(),
            Some("mkdir /transfers/a")
        );
        program
            .record(
                "mkdir /transfers/a",
                json!({"structuredContent":{"status":"created"}}),
            )
            .unwrap();
        assert_eq!(
            program.next_command().unwrap().as_deref(),
            Some("mkdir /transfers/a/sub")
        );
        program
            .record(
                "mkdir /transfers/a/sub",
                json!({"structuredContent":{"status":"created"}}),
            )
            .unwrap();
        assert_eq!(
            program.next_command().unwrap().as_deref(),
            Some(r#"mv {"path":"/transfers/a/x","to":"/transfers/a/sub/y"}"#)
        );
        program
            .record("mv", json!({"structuredContent":{"status":"renamed"}}))
            .unwrap();
        assert_eq!(
            program.next_command().unwrap().as_deref(),
            Some(r#"rm {"path":"/transfers/a","recursive":true}"#)
        );

        let remote_mv = Program::parse(
            r#"mv {"path":"/_users/alice/dev/a","to":"/_users/alice/dev/b"} && stat /_users/alice/dev/b"#,
        )
        .unwrap()
        .unwrap();
        assert!(remote_mv.needs_relay());
    }

    #[test]
    fn quoted_paths_and_cat_alias_behave_like_a_shell_without_eval() {
        assert_eq!(unquote_path("/plain").unwrap(), "/plain");
        assert_eq!(unquote_path("\"/a; b && c\"").unwrap(), "/a; b && c");
        assert_eq!(
            unquote_path("\"/dir/\\\"q\\\"\\\\x $HOME\"").unwrap(),
            "/dir/\"q\"\\x $HOME"
        );
        assert_eq!(
            unquote_path("'/a | $(echo no)'").unwrap(),
            "/a | $(echo no)"
        );
        assert!(unquote_path("\"/unclosed").is_err());
        assert!(unquote_path("'/a'extra").is_err());

        assert!(Program::parse("read \"/a; b | c\"").unwrap().is_none());
        let mut list = Program::parse(
            "exec \"/path with spaces/tool\" {\"data\":\"a; b\"} && cat \"/a; b\" | exec \"/path with spaces/sh\" -- head",
        )
        .unwrap()
        .unwrap();
        let first = list.next_command().unwrap().unwrap();
        assert_eq!(
            execution_arguments(split(&first).1).unwrap(),
            ("/path with spaces/tool".into(), json!({"data":"a; b"}))
        );
        list.record(&first, json!({"content":[{"text":"ok"}]}))
            .unwrap();
        assert_eq!(
            list.next_command().unwrap().as_deref(),
            Some("cat \"/a; b\"")
        );
        let raw = "line1\nline2";
        list.record("cat \"/a; b\"", json!({"content":[{"text":raw}]}))
            .unwrap();
        let piped = list.next_command().unwrap().unwrap();
        let (path, args) = execution_arguments(split(&piped).1).unwrap();
        assert_eq!(path, "/path with spaces/sh");
        assert_eq!(args, json!({"args":["-c","head"],"stdin":raw}));
    }

    #[test]
    fn echo_and_touch_work_without_eval_and_preserve_exact_bytes() {
        assert_eq!(echo_text("").unwrap(), "\n");
        assert_eq!(echo_text("hello world").unwrap(), "hello world\n");
        assert_eq!(echo_text("-n hello world").unwrap(), "hello world");
        assert_eq!(echo_text("-n \"a; b\" '$HOME'").unwrap(), "a; b $HOME");
        assert!(echo_text("\"unclosed").is_err());

        let mut list = Program::parse("echo -n \"hi\" | exec /bash -- wc -c")
            .unwrap()
            .unwrap();
        let first = list.next_command().unwrap().unwrap();
        assert_eq!(first, "echo -n \"hi\"");
        list.record(&first, json!({"content":[{"type":"text","text":"hi"}]}))
            .unwrap();
        let second = list.next_command().unwrap().unwrap();
        let (_, args) = execution_arguments(split(&second).1).unwrap();
        assert_eq!(args["stdin"], "hi");

        assert!(Program::parse("touch /a && rm -r \"/b c\"").is_ok());
    }

    #[test]
    fn ssh_and_posix_parsers_align_with_standard_cli() {
        assert_eq!(parse_ls_arg("").unwrap(), "");
        assert_eq!(parse_ls_arg("-la").unwrap(), "");
        assert_eq!(parse_ls_arg("-lah /docs").unwrap(), "/docs");
        assert_eq!(parse_ls_arg(r#"-l "/my docs""#).unwrap(), "/my docs");
        assert_eq!(
            parse_ls_arg(r#"{"path":"/a"}"#).unwrap(),
            r#"{"path":"/a"}"#
        );
        assert!(parse_ls_arg("--unknown /a").is_err());

        assert_eq!(parse_mkdir_arg("/a").unwrap(), ("/a".into(), false));
        assert_eq!(parse_mkdir_arg("-p /a/b").unwrap(), ("/a/b".into(), true));
        assert_eq!(
            parse_mkdir_arg(r#"--parents "/a b""#).unwrap(),
            ("/a b".into(), true)
        );

        assert_eq!(
            parse_mv_args(r#""/a b" "/c d""#).unwrap(),
            ("/a b".into(), "/c d".into())
        );
        assert_eq!(
            parse_mv_args(r#"{"path":"/a","to":"/b"}"#).unwrap(),
            ("/a".into(), "/b".into())
        );

        assert_eq!(
            parse_rm_args("-rf /tmp/x").unwrap(),
            ("/tmp/x".into(), true, true)
        );
        assert_eq!(
            parse_rm_args(r#"-f "/a b""#).unwrap(),
            ("/a b".into(), false, true)
        );
        assert_eq!(
            parse_rm_args("-r /dir").unwrap(),
            ("/dir".into(), true, false)
        );

        assert_eq!(
            parse_chmod_args("750 /docs").unwrap(),
            json!({"kind": "permissions", "path": "/docs", "mode": "0750"})
        );
        assert_eq!(
            parse_chmod_args(r#"0644 "/my docs""#).unwrap(),
            json!({"kind": "permissions", "path": "/my docs", "mode": "0644"})
        );
        assert!(parse_chmod_args("999 /docs").is_err());

        assert_eq!(
            parse_ssh("light uname -a").unwrap(),
            SshAction::Exec {
                owner: None,
                device: Some("light".into()),
                raw_path: None,
                shell: None,
                script: "uname -a".into(),
            }
        );
        assert_eq!(
            parse_ssh("-s pwsh alice@winbox 'Get-Date'").unwrap(),
            SshAction::Exec {
                owner: Some("alice".into()),
                device: Some("winbox".into()),
                raw_path: None,
                shell: Some("pwsh".into()),
                script: "Get-Date".into(),
            }
        );
        assert_eq!(
            parse_ssh("-T light -- cd /repo && git status").unwrap(),
            SshAction::Exec {
                owner: None,
                device: Some("light".into()),
                raw_path: None,
                shell: None,
                script: "cd /repo && git status".into(),
            }
        );
        // Verbatim `--` script after ssh must not be split by Program::parse
        assert!(
            Program::parse("ssh light -- cd /repo && git status")
                .unwrap()
                .is_none()
        );
        // Separate ssh stages joined by && are split as expected
        assert!(
            Program::parse("ssh light hostname && ssh dmit hostname")
                .unwrap()
                .is_some()
        );

        assert_eq!(
            parse_ssh("-N -L 18080:127.0.0.1:8080 -H light --ttl 600 arch-dmit").unwrap(),
            SshAction::Net("forward --host light --via arch-dmit --listen 127.0.0.1:18080 --target 127.0.0.1:8080 --ttl 600".into())
        );
        assert_eq!(
            parse_ssh("-D 1080 -H light arch-dmit").unwrap(),
            SshAction::Net(
                "open --host light --via arch-dmit --listen 127.0.0.1:1080 --mode socks5".into()
            )
        );
        assert_eq!(parse_ssh("--help").unwrap(), SshAction::Help);
        assert!(help_topic("files").is_some());
        assert!(help_topic("ssh").is_some());
        assert!(help_topic("nonexistent").is_none());
    }
}
