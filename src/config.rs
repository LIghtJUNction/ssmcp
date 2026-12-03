use axum::http::Uri;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    net::Ipv6Addr,
    path::{Path, PathBuf},
};

use crate::Result;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    local: Option<Local>,
    #[serde(default)]
    hosts: BTreeMap<String, Host>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Local {
    pub(crate) port: u16,
    #[serde(deserialize_with = "deserialize_mounts")]
    pub(crate) mounts: Mounts,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Host {
    #[serde(default)]
    alias: Option<String>,
    pub(crate) token_env: Option<String>,
    #[serde(default = "https_port")]
    pub(crate) server_port: u16,
    pub(crate) ca_file: Option<PathBuf>,
    pub(crate) port: u16,
    #[serde(deserialize_with = "deserialize_mounts")]
    pub(crate) mounts: Mounts,
}

pub(crate) type Mounts = BTreeMap<String, Uri>;

pub(crate) fn valid_name(name: &str) -> bool {
    name.as_bytes()
        .first()
        .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

fn https_port() -> u16 {
    443
}

fn valid_destination(destination: &str) -> bool {
    let Some((username, host)) = destination.split_once('@') else {
        return false;
    };
    let ipv6 = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .is_some_and(|host| host.parse::<Ipv6Addr>().is_ok());
    valid_name(username) && (valid_name(host) || ipv6)
}

fn valid_mount(path: &str) -> bool {
    path == "/"
        || path.strip_prefix('/').is_some_and(|path| {
            path.split('/').all(|segment| {
                !matches!(segment, "" | "." | "..")
                    && segment
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"._~-".contains(&byte))
            })
        })
}

fn validate_mounts(section: &str, port: u16, mounts: &Mounts) -> Result<()> {
    if port == 0 || mounts.is_empty() {
        return Err(format!("{section} needs a nonzero port and at least one mount").into());
    }
    for (path, upstream) in mounts {
        if !valid_mount(path) {
            return Err(format!("{section} has an invalid mount path {path:?}").into());
        }
        let loopback = upstream.authority().is_some_and(|authority| {
            !authority.as_str().contains('@')
                && matches!(authority.host(), "127.0.0.1" | "[::1]")
                && (authority.as_str() == authority.host()
                    || authority.port_u16().is_some_and(|port| port != 0))
        });
        if upstream.scheme_str() != Some("http") || !loopback || upstream.query().is_some() {
            return Err(format!(
                "{section} mount {path:?} needs a loopback HTTP URL without a query"
            )
            .into());
        }
    }
    Ok(())
}

impl Config {
    pub(crate) fn load(path: &Path) -> Result<Self> {
        let contents =
            fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
        // Parse the URL explicitly so the configuration does not depend on an HTTP
        // client's serialization format.
        let mut config: Self =
            toml::from_str(&contents).map_err(|error| format!("{}: {error}", path.display()))?;
        if let Some(base) = path.parent() {
            for host in config.hosts.values_mut() {
                if let Some(ca) = &mut host.ca_file {
                    *ca = base.join(&*ca);
                }
            }
        }
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        if let Some(local) = &self.local {
            validate_mounts("local", local.port, &local.mounts)?;
        }
        let mut aliases = BTreeSet::new();
        for (destination, host) in &self.hosts {
            if !valid_destination(destination) {
                return Err(format!("invalid destination {destination:?}").into());
            }
            if let Some(alias) = &host.alias
                && (!valid_name(alias) || !aliases.insert(alias))
            {
                return Err(format!("invalid or duplicate host alias {alias:?}").into());
            }
            if host.server_port == 0 {
                return Err(format!("{destination} needs a nonzero server_port").into());
            }
            validate_mounts(destination, host.port, &host.mounts)?;
        }
        Ok(())
    }

    pub(crate) fn local(&self) -> Result<&Local> {
        self.local
            .as_ref()
            .ok_or_else(|| "missing [local] configuration".into())
    }

    pub(crate) fn host(&self, target: &str) -> Result<(&str, &Host)> {
        self.hosts
            .get_key_value(target)
            .or_else(|| {
                self.hosts
                    .iter()
                    .find(|(_, host)| host.alias.as_deref() == Some(target))
            })
            .map(|(destination, host)| (destination.as_str(), host))
            .ok_or_else(|| format!("no configured destination or alias {target:?}").into())
    }
}

pub(crate) fn default_path() -> Result<PathBuf> {
    if let Some(path) = env::var_os("XDG_CONFIG_HOME").filter(|path| !path.is_empty()) {
        return Ok(PathBuf::from(path).join("ssmcp/config.toml"));
    }
    let home = env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|path| !path.is_empty())
        .ok_or("cannot determine the config directory; use -F FILE")?;
    Ok(PathBuf::from(home).join(".config/ssmcp/config.toml"))
}

fn deserialize_mounts<'de, D>(deserializer: D) -> std::result::Result<Mounts, D::Error>
where
    D: serde::Deserializer<'de>,
{
    BTreeMap::<String, String>::deserialize(deserializer)?
        .into_iter()
        .map(|(path, upstream)| {
            if upstream.contains('#') {
                return Err(serde::de::Error::custom(format!(
                    "mount {path:?} URL has a fragment"
                )));
            }
            let uri = upstream.parse().map_err(serde::de::Error::custom)?;
            Ok((path, uri))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::Config;

    #[test]
    fn alias_and_destination_resolve_to_the_same_mounts() {
        let config: Config = toml::from_str(
            r#"
[hosts."alice@server"]
alias = "dev"
port = 8080
[hosts."alice@server".mounts]
"/mcp/notes" = "http://127.0.0.1:4100/mcp"
"#,
        )
        .unwrap();
        config.validate().unwrap();
        let (destination, by_alias) = config.host("dev").unwrap();
        let (_, by_name) = config.host("alice@server").unwrap();
        assert_eq!(destination, "alice@server");
        assert!(std::ptr::eq(by_alias, by_name));
        assert!(config.host("unknown").is_err());
    }

    #[test]
    fn ambiguous_aliases_and_nonlocal_upstreams_are_rejected() {
        let input = r#"
[hosts."alice@server"]
alias = "dev"
port = 8080
[hosts."alice@server".mounts]
"/mcp" = "http://127.0.0.1:4100/mcp"
[hosts."bob@server"]
alias = "dev"
port = 9090
[hosts."bob@server".mounts]
"/mcp" = "http://127.0.0.1:4200/mcp"
"#;
        let duplicate: Config = toml::from_str(input).unwrap();
        assert!(
            duplicate
                .validate()
                .unwrap_err()
                .to_string()
                .contains("duplicate")
        );

        let external = input.replace("127.0.0.1:4100", "10.0.0.1:4100");
        let external: Config = toml::from_str(&external).unwrap();
        assert!(
            external
                .validate()
                .unwrap_err()
                .to_string()
                .contains("loopback")
        );
    }
}
