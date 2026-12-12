//! Final text projection for interactive clients. Keep structured data for
//! routing, access decisions, pipelines, and ordinary filesystem consumers.
use serde_json::{Value, json};

pub(crate) const KEY: &str = "ssmcp.dev/terminal";

#[derive(Clone, Copy)]
pub(crate) enum Format {
    List,
    Cwd,
    Stat,
    Read,
    Write,
    Process,
}

impl Format {
    pub(crate) fn requested(rpc: &Value) -> Option<Self> {
        let params = &rpc["params"];
        if rpc["method"] != "tools/call"
            || params["name"] != "shell"
            || params["_meta"][KEY] != "text"
        {
            return None;
        }
        let args = &params["arguments"];
        if args.get("interpreter").is_some() {
            return Some(Self::Process);
        }
        let mut words = args["command"].as_str()?.split_whitespace();
        let mut verb = words.next()?;
        if verb == "resume" {
            words.next()?;
            verb = words.next()?;
        }
        Some(match verb {
            "ls" => Self::List,
            "stat" => Self::Stat,
            "pwd" | "cd" | "chroot" => Self::Cwd,
            "read" => Self::Read,
            "write" | "create" | "append" | "edit" => Self::Write,
            _ => Self::Process,
        })
    }

    pub(crate) fn apply(self, result: &mut Value) -> bool {
        let data = &result["structuredContent"];
        let Some(text) = self.render(data, result["isError"] == true) else {
            return false;
        };
        let Some(fields) = result.as_object_mut() else {
            return false;
        };
        fields.remove("structuredContent");
        fields.insert("content".into(), json!([{"type": "text", "text": text}]));
        true
    }

    fn render(self, data: &Value, failed: bool) -> Option<String> {
        if let (Some(stdout), Some(code)) = (data["stdout"].as_str(), data["exitCode"].as_i64()) {
            let mut text = stdout.to_owned();
            if data["stdoutTruncated"] == true {
                add(&mut text, "[stdout truncated to 256 KiB]");
            }
            if let Some(stderr) = data["stderr"].as_str() {
                add(&mut text, stderr);
            }
            if data["stderrTruncated"] == true {
                add(&mut text, "[stderr truncated to 256 KiB]");
            }
            if code != 0 {
                add(&mut text, &format!("[exit {code}]"));
            }
            return Some(text);
        }
        if failed {
            return None;
        }
        match self {
            Self::List => {
                if let Some(entries) = data["entries"].as_array() {
                    let mut lines = String::new();
                    for item in entries {
                        add(&mut lines, &name(item)?);
                    }
                    Some(lines)
                } else if data["kind"] == "file" {
                    name(data)
                } else {
                    None
                }
            }
            Self::Cwd => Some(escape(data["cwd"].as_str()?)),
            Self::Stat => Some(format!(
                "{}  {}  {}  {}",
                data["mode"].as_str().unwrap_or("-"),
                data["kind"].as_str()?,
                data["size"]
                    .as_u64()
                    .map_or_else(|| "-".to_owned(), |n| n.to_string()),
                escape(data["path"].as_str()?)
            )),
            Self::Read => data["text"]
                .as_str()
                .or_else(|| data["base64"].as_str())
                .map(str::to_owned),
            Self::Write => match data["status"].as_str()? {
                status @ ("written" | "created" | "appended" | "edited") => {
                    Some(format!("{status} {}", escape(data["path"].as_str()?)))
                }
                _ => None,
            },
            Self::Process => None,
        }
    }
}

fn name(item: &Value) -> Option<String> {
    let value = item["name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| item["path"].as_str()?.rsplit('/').next())
        .filter(|s| !s.is_empty())?;
    let mut line = escape(value);
    if item["kind"] == "directory" {
        line.push('/');
    }
    Some(line)
}

fn escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

fn add(text: &mut String, line: &str) {
    if !line.is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_requested_final_shell_result_is_text() {
        let mut rpc =
            json!({"method":"tools/call","params":{"name":"shell","arguments":{"command":"ls /"}}});
        assert!(Format::requested(&rpc).is_none());
        rpc["params"]["_meta"] = json!({(KEY):"text"});
        let format = Format::requested(&rpc).unwrap();
        let mut result = json!({"resultType":"complete","_meta":{"tool":1},"structuredContent":{"entries":[
            {"name":"bash","size":21}, {"name":"two\nlines","kind":"directory"}, {"path":"/文件"}]}});
        assert!(format.apply(&mut result));
        assert_eq!(
            result,
            json!({"resultType":"complete","_meta":{"tool":1},
            "content":[{"type":"text","text":"bash\ntwo\\nlines/\n文件"}]})
        );
        rpc["params"]["arguments"]["interpreter"] = json!("/bin/bash");
        let mut custom = json!({"structuredContent":{"entries":[]}});
        assert!(!Format::requested(&rpc).unwrap().apply(&mut custom));
        rpc["params"]["name"] = json!("other");
        assert!(Format::requested(&rpc).is_none());
    }

    #[test]
    fn files_and_process_streams_are_opaque() {
        let raw = r#"{"entries":[]}"#;
        let stream = json!({"stdout":raw,"exitCode":0});
        assert_eq!(Format::List.render(&stream, false).unwrap(), raw);
        assert_eq!(
            Format::Read.render(&json!({"text":raw}), false).unwrap(),
            raw
        );
        assert_eq!(
            Format::List.render(&json!({"entries":[]}), false).unwrap(),
            ""
        );
        assert_eq!(
            Format::Cwd.render(&json!({"cwd":"/work"}), false).unwrap(),
            "/work"
        );
        assert_eq!(
            Format::Process
                .render(
                    &json!({"stdout":"one\ntwo\n","stderr":"no\n","exitCode":2}),
                    true
                )
                .unwrap(),
            "one\ntwo\nno\n[exit 2]"
        );
        let mut denied = json!({"isError":true,"content":[{"type":"text","text":"denied"}],
            "structuredContent":{"status":"human_action_required","url":"https://invalid.test/"}});
        assert!(!Format::Write.apply(&mut denied));
        assert_eq!(denied["content"][0]["text"], "denied");
    }
}
