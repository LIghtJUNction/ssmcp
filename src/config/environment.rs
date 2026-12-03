use std::{collections::BTreeMap, env, fs, io, path::Path};

use crate::Result;

/// Publisher settings from the companion file, with the process environment taking precedence.
#[derive(Default)]
pub(crate) struct Environment {
    variables: BTreeMap<String, String>,
}

impl Environment {
    pub(crate) fn load(directory: &Path) -> Result<Self> {
        let path = directory.join("ssmcp.env");
        match fs::read_to_string(&path) {
            Ok(text) => {
                Self::parse(&text).map_err(|error| format!("{}:{error}", path.display()).into())
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("{}: {error}", path.display()).into()),
        }
    }

    fn parse(text: &str) -> Result<Self> {
        let mut variables = BTreeMap::new();
        for (index, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with(['#', ';']) {
                continue;
            }
            let Some((name, value)) = line.split_once('=') else {
                return Err(format!("{}: expected NAME=value", index + 1).into());
            };
            let name = name.trim();
            if !valid_name(name) {
                return Err(format!("{}: invalid environment variable name", index + 1).into());
            }
            let value = parse_value(value.trim())
                .map_err(|error| format!("{}: {error} for {name}", index + 1))?;
            variables.insert(name.to_owned(), value);
        }
        Ok(Self { variables })
    }

    pub(crate) fn read(&self, name: &str, fallback: Option<&str>) -> Result<String> {
        if !valid_name(name) {
            return Err("invalid environment variable reference".into());
        }
        match env::var(name) {
            Ok(value) => Ok(value),
            Err(env::VarError::NotPresent) => self
                .variables
                .get(name)
                .cloned()
                .or_else(|| fallback.map(str::to_owned))
                .ok_or_else(|| {
                    format!("environment variable {name} is unset; set it in ssmcp.env").into()
                }),
            Err(env::VarError::NotUnicode(_)) => {
                Err(format!("environment variable {name} is not valid UTF-8").into())
            }
        }
    }

    pub(super) fn expand(&self, mut input: &str) -> Result<String> {
        let mut output = String::new();
        while let Some((before, tail)) = input.split_once("${") {
            output.push_str(before);
            let (expression, rest) = tail
                .split_once('}')
                .ok_or("unfinished environment reference")?;
            let (name, fallback) = expression
                .split_once(":-")
                .map_or((expression, None), |(name, value)| (name, Some(value)));
            output.push_str(&self.read(name, fallback)?);
            input = rest;
        }
        output.push_str(input);
        Ok(output)
    }
}

pub(super) fn valid_name(name: &str) -> bool {
    name.as_bytes()
        .first()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn parse_value(value: &str) -> Result<String> {
    if value.contains('\0') {
        return Err("environment value contains a NUL character".into());
    }
    if let Some(quoted) = value.strip_prefix('\'') {
        return quoted
            .strip_suffix('\'')
            .filter(|value| !value.contains('\''))
            .map(str::to_owned)
            .ok_or_else(|| "invalid single quoted value".into());
    }
    let (quoted, value) = match value.strip_prefix('"') {
        Some(quoted) => (
            true,
            quoted
                .strip_suffix('"')
                .ok_or("missing closing double quote")?,
        ),
        None => (false, value),
    };
    let mut chars = value.chars();
    let mut result = String::new();
    while let Some(character) = chars.next() {
        match character {
            '\\' => {
                let escaped = chars.next().ok_or("unfinished escape sequence")?;
                if quoted && !matches!(escaped, '"' | '\\' | '$' | '`') {
                    result.push('\\');
                }
                result.push(escaped);
            }
            '"' if quoted => return Err("unexpected double quote".into()),
            _ => result.push(character),
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::Environment;

    #[test]
    fn environment_file_uses_literal_assignments_and_reports_lines() {
        let environment = Environment::parse(
            "# Comment\nSSMCP_TEST_FILE_VALUE=hello world\nSSMCP_TEST_QUOTED='$HOME and # still literal'\nSSMCP_TEST_ESCAPED=\"a\\\"b\"\n",
        ).unwrap();
        assert_eq!(
            environment.read("SSMCP_TEST_FILE_VALUE", None).unwrap(),
            "hello world"
        );
        assert_eq!(
            environment.read("SSMCP_TEST_QUOTED", None).unwrap(),
            "$HOME and # still literal"
        );
        assert_eq!(
            environment.read("SSMCP_TEST_ESCAPED", None).unwrap(),
            "a\"b"
        );
        assert!(
            Environment::parse("OK=1\nBAD KEY=2")
                .err()
                .unwrap()
                .to_string()
                .contains("2:")
        );
    }
}
