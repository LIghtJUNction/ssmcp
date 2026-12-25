//! Collaboration is instance-local. Only Meter resolves account identities and ACLs.
use super::*;

pub(super) fn virtual_path(path: &str) -> bool {
    path == "/_teams" || path.starts_with("/_teams/") || path.starts_with("/_users/@")
}

pub(super) fn explicit_device_path(path: &str) -> bool {
    if let Some(rest) = path.strip_prefix("/_hosts/") {
        return rest
            .split_once('/')
            .is_some_and(|(device, tail)| !device.is_empty() && !tail.is_empty());
    }
    if let Some(rest) = path.strip_prefix("/_users/") {
        let mut parts = rest.splitn(3, '/');
        let Some(owner) = parts.next() else {
            return false;
        };
        let Some(device) = parts.next() else {
            return false;
        };
        let Some(tail) = parts.next() else {
            return false;
        };
        return !owner.is_empty()
            && !owner.starts_with('@')
            && !device.is_empty()
            && !tail.is_empty();
    }
    false
}

pub(super) const HELP: &str = r#"ls /_teams                    List your team folders
mkdir /_teams/NAME/DIR        Create a team subdirectory
team {"kind":"create","team":"studio"}
team {"kind":"add","team":"studio","user":"alice","role":"writer"}
team {"kind":"remove","team":"studio","user":"alice"}
append {"path":"/_teams/studio/chat.log","text":"Hello"}
request {"path":"/_users/@demo/hello.txt","permissions":"r--"}
request {"path":"/_users/alice/light","paths":["/a","/b"],"permissions":"r--"}
request {"path":"/_users/alice","select":true,"permissions":"r--"}
invite {"path":"/_users/OWNER/light/docs","user":"alice","permissions":"r--","expires_in":600}
probe {"path":"/_users/OWNER/light/docs","user":"@demo"}
inbox                         Review collaboration requests and invitations
cancel ID                     Withdraw your pending request or invitation
access {"kind":"release","path":"/_users/@demo/hello.txt"}
access {"kind":"revoke","path":"/_users/OWNER/light/docs","user":"alice"}"#;

impl Relay {
    pub(super) async fn collaboration_command(
        &self,
        key: &str,
        bearer: &HeaderValue,
        client: &str,
        shell: &Shell,
        verb: &str,
        arg: &str,
    ) -> Result<Value, Value> {
        let query = match verb {
            "inbox" if arg.is_empty() => json!({"op":"inbox"}),
            "cancel" if !arg.is_empty() => json!({"op":"cancel","action_id":arg}),
            "inbox" | "cancel" => return Err(tool_error("use inbox or cancel ID")),
            _ => {
                let mut fields: serde_json::Map<String, Value> = serde_json::from_str(arg)
                    .map_err(|_| tool_error("provide JSON collaboration arguments"))?;
                let kind = if verb == "team" {
                    if shell.root != "/" {
                        return Err(tool_error("use the root shell to manage teams"));
                    }
                    let name = fields
                        .remove("kind")
                        .ok_or_else(|| tool_error("team kind required"))?;
                    format!("team_{}", name.as_str().unwrap_or(""))
                } else if verb == "access" {
                    match fields
                        .remove("kind")
                        .and_then(|v| v.as_str().map(String::from))
                        .as_deref()
                    {
                        Some("release") => "release".to_owned(),
                        Some("revoke") => "revoke".to_owned(),
                        _ => return Err(tool_error("invalid collaboration action")),
                    }
                } else {
                    if fields.contains_key("kind") {
                        return Err(tool_error("unexpected action kind"));
                    }
                    verb.to_owned()
                };
                fields.insert("kind".into(), json!(kind));
                let path = if verb == "team" {
                    String::new()
                } else {
                    let raw = fields
                        .remove("path")
                        .ok_or_else(|| tool_error("explicit path required"))?;
                    let raw = raw
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .ok_or_else(|| tool_error("explicit path required"))?;
                    normalized(&shell.root, &shell.cwd, raw).map_err(tool_error)?
                };
                json!({"op":"collaboration","path":path,"action":fields})
            }
        };
        let target = if verb == "probe" {
            let path = query["path"].as_str().unwrap_or("");
            if !explicit_device_path(path) {
                return Err(tool_error("use an explicit device path"));
            }
            let t = self.access_target(key, bearer, client, path, None).await?;
            if t.key != key || t.projection {
                return Err(tool_error("own device required"));
            }
            self.access_check(bearer, client, &t, "inspect").await?;
            Some(t)
        } else {
            None
        };
        let result = self
            .access_query(bearer, query, client)
            .await
            .map_err(|status| {
                tool_error(match status {
                    StatusCode::BAD_REQUEST => {
                        "Check the path, recipient, permission mask and expiry"
                    }
                    StatusCode::FORBIDDEN | StatusCode::NOT_FOUND => {
                        "Collaboration request unavailable or denied"
                    }
                    _ => "Collaboration service unavailable",
                })
            })?;
        if let Some(t) = target {
            if result["allowed"] != true
                || result["owner_key"] != key
                || result["device"] != t.device
                || result["path"] != t.path
            {
                return Err(tool_error("Test invitation unavailable"));
            }
            // Test accounts never receive publisher content, schemas, command
            // execution or a credential. Only an explicit sample grant reads data.
            let node = self.publisher_stat(&t).await?;
            if node_mode(&node).is_none_or(|mode| mode & 0o400 == 0) {
                return Err(tool_error("Publisher denied read access"));
            }
            let operation = if result["read_sample"] == true {
                if node["kind"] != "file" || node_mode(&node).is_some_and(|mode| mode & 0o100 != 0)
                {
                    return Err(tool_error("Select a non-executable test file"));
                }
                self.access_check(bearer, client, &t, "read").await?;
                let response = self
                    .access_send(
                        &t,
                        &format!(
                            "read {}",
                            json!({"path":t.path,"offset":0,"limit":1,"encoding":"base64"})
                        ),
                    )
                    .await
                    .map_err(|_| tool_error("Test read failed"))?;
                let sample = &response["structuredContent"];
                if response["isError"] == true
                    || sample["path"] != t.path
                    || sample["base64"]
                        .as_str()
                        .filter(|s| s.len() <= 4)
                        .and_then(|s| data_encoding::BASE64.decode(s.as_bytes()).ok())
                        .is_none_or(|bytes| bytes.len() > 1)
                {
                    return Err(tool_error("Test read failed"));
                }
                "read"
            } else {
                "stat"
            };
            return Ok(output(
                json!({"allowed":true,"path":t.display,"operation":operation,"kind":if node["kind"]=="directory"{"directory"}else{"file"}}),
            ));
        }
        Ok(output(result))
    }
    pub(super) async fn collaboration_fs(
        &self,
        bearer: &HeaderValue,
        client: &str,
        shell: &mut Shell,
        verb: &str,
        path: &str,
        mut args: Option<Value>,
    ) -> Result<Value, Value> {
        if verb != "exec"
            && let Some(Value::Object(fields)) = &mut args
        {
            fields.remove("path");
        }
        let result = self
            .access_query(
                bearer,
                json!({"op":"workspace","permission":verb,"path":path,"action":args}),
                client,
            )
            .await
            .map_err(|_| tool_error("Operation denied or team/test path unavailable"))?;
        if matches!(verb, "cd" | "chroot") {
            if result["kind"] != "directory" || result["path"] != path {
                return Err(tool_error("directory required"));
            }
            if verb == "chroot" {
                shell.root = path.to_owned();
            }
            shell.cwd = path.to_owned();
            return Ok(output(location(shell)));
        }
        Ok(output(result))
    }
}

#[cfg(test)]
mod tests {
    use super::explicit_device_path;

    #[test]
    fn explicit_device_path_accepts_canonical_and_legacy_device_paths() {
        assert!(explicit_device_path("/_users/alice/light/docs"));
        assert!(explicit_device_path("/_users/alice/~light/docs"));
        assert!(explicit_device_path("/_hosts/light/docs"));
        assert!(!explicit_device_path("/_users/@demo/hello.txt"));
        assert!(!explicit_device_path("/_users/alice"));
        assert!(!explicit_device_path("/_users/alice/light"));
        assert!(!explicit_device_path("/_hosts/light"));
        assert!(!explicit_device_path("/_teams/studio/chat.log"));
        assert!(!explicit_device_path("/docs"));
    }
}
