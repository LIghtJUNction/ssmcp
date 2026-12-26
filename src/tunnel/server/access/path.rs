//! Pure path normalization and shell argument helpers for access routing.
use serde_json::Value;

pub(super) fn path_within(root: &str, path: &str) -> bool {
    root == "/"
        || path == root
        || path
            .strip_prefix(root)
            .is_some_and(|rest| rest.starts_with('/'))
}

pub(super) fn system_virtual_path(path: &str) -> bool {
    path == "/_admin"
        || path.starts_with("/_admin/")
        || path
            .strip_prefix("/_users/")
            .and_then(|rest| rest.split('/').next())
            .is_some_and(|name| name.eq_ignore_ascii_case("public"))
}

pub(super) fn public_target_path(path: &str) -> Result<String, &'static str> {
    let path = normalized("/", "/", path)?;
    if path == "/_" || path.starts_with("/_/") {
        return Err("reserved resource namespace");
    }
    Ok(path)
}

pub(super) fn split(value: &str) -> (&str, &str) {
    value
        .split_once(char::is_whitespace)
        .map_or((value, ""), |(head, tail)| (head, tail.trim_start()))
}

pub(super) fn child(path: &str, name: &str) -> String {
    format!("{}/{name}", path.trim_end_matches('/'))
}

pub(super) fn normalized(root: &str, cwd: &str, input: &str) -> Result<String, &'static str> {
    // This is a JSON shell path, not a URI. Percent escapes are literal filename
    // bytes and are never decoded; provider names such as "a%2Fb" stay one entry.
    if input.len() > 4096 || input.chars().any(|c| c.is_control() || c == '\\') {
        return Err("invalid resource path");
    }
    let absolute = input.starts_with('/');
    let base = if absolute { root } else { cwd };
    let mut parts: Vec<&str> = base.split('/').filter(|s| !s.is_empty()).collect();
    let floor = root.split('/').filter(|s| !s.is_empty()).count();
    for part in input.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.len() > floor => {
                parts.pop();
            }
            ".." => {}
            value => parts.push(value),
        }
    }
    Ok(format!("/{}", parts.join("/")))
}

pub(super) fn arguments(input: &str) -> Result<(String, Option<Value>), &'static str> {
    if input.starts_with('{') {
        let object: Value = serde_json::from_str(input).map_err(|_| "invalid JSON arguments")?;
        let path = object["path"].as_str().ok_or("provide a path")?.to_owned();
        Ok((path, Some(object)))
    } else {
        Ok((
            crate::shell_program::unquote_path(input)?.into_owned(),
            None,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalized_enforces_chroot_floor_and_rejects_control_chars() {
        assert_eq!(
            normalized("/_users/me/box", "/_users/me/box/sub", "../../..").unwrap(),
            "/_users/me/box"
        );
        assert_eq!(normalized("/", "/a/b", "../c/./d").unwrap(), "/a/c/d");
        assert_eq!(normalized("/", "/", "/a%2Fb").unwrap(), "/a%2Fb");
        assert!(normalized("/", "/", "bad\\path").is_err());
        assert!(normalized("/", "/", "bad\npath").is_err());
    }

    #[test]
    fn public_target_and_system_paths_are_classified() {
        assert!(public_target_path("/_/actions/1").is_err());
        assert!(public_target_path("/_").is_err());
        assert_eq!(public_target_path("/notes/a").unwrap(), "/notes/a");
        assert!(system_virtual_path("/_admin"));
        assert!(system_virtual_path("/_users/Public/readme"));
        assert!(!system_virtual_path("/_users/alice/readme"));
    }

    #[test]
    fn path_within_and_arguments_work() {
        assert!(path_within("/", "/anything"));
        assert!(path_within("/_users/me/a", "/_users/me/a/file"));
        assert!(!path_within("/_users/me/a", "/_users/me/ab/file"));
        assert_eq!(split("ls   /_users/me"), ("ls", "/_users/me"));
        assert_eq!(child("/", "x"), "/x");
        assert_eq!(child("/a/", "x"), "/a/x");
        let (p, obj) = arguments(r#"{"path":"/_users/me/a","limit":5}"#).unwrap();
        assert_eq!(p, "/_users/me/a");
        assert_eq!(obj.unwrap()["limit"], 5);
        assert!(arguments(r#"{"limit":5}"#).is_err());
    }
}
