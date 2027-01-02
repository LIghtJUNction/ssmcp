//! Device-qualified shell routing shared by ssmcpd transports.
use super::{DEFAULT_PUBLISHER, PUBLISHERS_DIR, USERS_DIR, valid_publisher};
use serde_json::{Value, json};

pub(super) fn split(value: &str) -> (&str, &str) {
    value
        .split_once(char::is_whitespace)
        .map_or((value, ""), |(head, tail)| (head, tail.trim_start()))
}

fn valid_device(name: &str) -> bool {
    name == DEFAULT_PUBLISHER || valid_publisher(name)
}

pub(super) fn valid_context(context: &str) -> bool {
    context.len() == 32 && context.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(super) enum Route {
    UsersCatalog,
    Catalog,
    Device(String, String),
    Local { root_listing: bool },
}

pub(super) fn route(command: &str) -> Route {
    let (verb, argument) = split(command.trim());
    if verb == "ssh"
        && let Ok(crate::shell_program::SshAction::Exec {
            owner: None,
            device,
            raw_path,
            shell,
            script,
        }) = crate::shell_program::parse_ssh(argument)
    {
        if let Some(host) = device.filter(|h| valid_device(h)) {
            let sh = shell.unwrap_or_else(|| "bash".to_owned());
            let sh_path = format!("/{}", sh.trim_start_matches('/'));
            let cmd = format!(
                "exec {}",
                json!({"path": sh_path, "args": {"args": ["-c", script]}})
            );
            return Route::Device(host, cmd);
        }
        if let Some(raw) = raw_path
            && let Some(rest) = raw.strip_prefix("/_users/me/")
        {
            let (host, mount) = rest.split_once('/').unwrap_or((rest, ""));
            if valid_device(host) {
                let cmd = format!(
                    "exec {}",
                    json!({"path": format!("/{mount}"), "args": {"args": ["-c", script]}})
                );
                return Route::Device(host.to_owned(), cmd);
            }
        }
    }
    let path_argument = argument
        .starts_with('{')
        .then(|| serde_json::from_str::<Value>(argument).ok())
        .flatten();
    let ls_parsed = (verb == "ls" && path_argument.is_none())
        .then(|| crate::shell_program::parse_ls_arg(argument).ok())
        .flatten();
    let path = path_argument
        .as_ref()
        .and_then(|arguments| arguments["path"].as_str())
        .or(ls_parsed.as_deref())
        .unwrap_or(argument);
    let plain_ls = verb == "ls"
        && path_argument.as_ref().is_none_or(|arguments| {
            arguments
                .as_object()
                .is_some_and(|fields| fields.len() == 1)
        });
    let users_catalog = plain_ls && path.trim_end_matches('/') == USERS_DIR;
    let catalog = plain_ls && path.trim_end_matches('/') == PUBLISHERS_DIR;
    let target = if verb == "resume" {
        let (context, tail) = split(argument);
        context.split_once(':').and_then(|(host, context)| {
            (valid_device(host) && valid_context(context) && !tail.is_empty())
                .then(|| (host.to_owned(), format!("resume {context} {tail}")))
        })
    } else if verb == "mv" {
        crate::shell_program::parse_mv_args(argument)
            .ok()
            .and_then(|(from, to)| {
                let (from_host, from_mount) = from
                    .strip_prefix("/_users/me/")?
                    .split_once('/')
                    .unwrap_or(("", ""));
                let (to_host, to_mount) = to
                    .strip_prefix("/_users/me/")?
                    .split_once('/')
                    .unwrap_or(("", ""));
                (valid_device(from_host)
                    && from_host == to_host
                    && !from_mount.is_empty()
                    && !to_mount.is_empty())
                .then(|| {
                    (
                        from_host.to_owned(),
                        format!(
                            "mv {}",
                            json!({"path": format!("/{from_mount}"), "to": format!("/{to_mount}")})
                        ),
                    )
                })
            })
    } else if verb == "rm" {
        crate::shell_program::parse_rm_args(argument).ok().and_then(
            |(rm_path, recursive, force)| {
                let rest = rm_path.strip_prefix("/_users/me/")?;
                let (host, mount) = rest.split_once('/').unwrap_or((rest, ""));
                valid_device(host).then(|| {
                    let mut flags = String::new();
                    if recursive {
                        flags.push_str("-r ");
                    }
                    if force {
                        flags.push_str("-f ");
                    }
                    (host.to_owned(), format!("rm {flags}/{mount}"))
                })
            },
        )
    } else if verb == "mkdir" {
        crate::shell_program::parse_mkdir_arg(argument)
            .ok()
            .and_then(|(mk_path, parents)| {
                let rest = mk_path.strip_prefix("/_users/me/")?;
                let (host, mount) = rest.split_once('/').unwrap_or((rest, ""));
                valid_device(host).then(|| {
                    let flag = if parents { "-p " } else { "" };
                    (host.to_owned(), format!("mkdir {flag}/{mount}"))
                })
            })
    } else if matches!(
        verb,
        "stat"
            | "ls"
            | "read"
            | "cat"
            | "touch"
            | "edit"
            | "write"
            | "create"
            | "append"
            | "cd"
            | "chroot"
            | "exec"
    ) {
        path.strip_prefix("/_users/me/").and_then(|path| {
            let (host, mount) = path.split_once('/').unwrap_or((path, ""));
            valid_device(host).then(|| {
                let path = format!("/{mount}");
                let arguments = match &path_argument {
                    Some(arguments) => {
                        let mut arguments = arguments.clone();
                        arguments["path"] = json!(path);
                        arguments.to_string()
                    }
                    None => path,
                };
                (host.to_owned(), format!("{verb} {arguments}"))
            })
        })
    } else {
        None
    };
    if users_catalog {
        Route::UsersCatalog
    } else if catalog {
        Route::Catalog
    } else if let Some((host, command)) = target {
        Route::Device(host, command)
    } else {
        Route::Local {
            root_listing: verb == "ls" && matches!(path, "" | "/"),
        }
    }
}

fn device_path(host: &str, path: &str) -> String {
    format!("{PUBLISHERS_DIR}/{host}{}", path.trim_end_matches('/'))
}

pub(super) fn qualify(host: &str, command: &str, mut result: Value) -> Value {
    let (verb, argument) = split(command);
    let resumed = verb == "resume";
    let verb = if resumed {
        split(split(argument).1).0
    } else {
        verb
    };
    if verb != "exec"
        && result["isError"] != true
        && let Some(data) = result.get_mut("structuredContent")
        && (data["context"].is_string() || data["path"].is_string())
    {
        if let Some(context) = data["context"]
            .as_str()
            .filter(|context| valid_context(context))
        {
            data["context"] = json!(format!("{host}:{context}"));
        } else if !resumed && let Some(path) = data["path"].as_str() {
            data["path"] = json!(device_path(host, path));
            if let Some(entries) = data.get_mut("entries").and_then(Value::as_array_mut) {
                for entry in entries {
                    if let Some(path) = entry["path"].as_str() {
                        entry["path"] = json!(device_path(host, path));
                    }
                }
            }
        }
        if verb != "read" {
            result = output(data.take());
        }
    }
    result
}

pub(super) fn users_catalog() -> Value {
    output(
        json!({"path":USERS_DIR,"kind":"directory","mode":"0555","entries":[device_entry(PUBLISHERS_DIR, "me")]}),
    )
}

pub(super) fn catalog(names: impl Iterator<Item = String>) -> Value {
    let entries: Vec<_> = names
        .map(|name| device_entry(&format!("{PUBLISHERS_DIR}/{name}"), &name))
        .collect();
    output(json!({"path":PUBLISHERS_DIR,"kind":"directory","mode":"0555","entries":entries}))
}

pub(super) fn device_entry(path: &str, name: &str) -> Value {
    json!({"kind": "directory", "name": name, "path": path, "mode":"0555"})
}

pub(crate) fn output(value: Value) -> Value {
    json!({"content": [{"type": "text", "text": value.to_string()}], "structuredContent": value})
}

pub(crate) fn tool_error(message: &str) -> Value {
    json!({"content": [{"type": "text", "text": message}], "isError": true})
}
