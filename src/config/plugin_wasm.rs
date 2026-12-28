//! Management CLI for server-side `wasmcp` WebAssembly Component Model plugin
//! manifests (`plugins/wasmcp-manifest.schema.json`) and registries.
//!
//! This module validates manifests, verifies component SHA-256 digests, renders
//! `[[tools.wasm]]` snippets for `receiver.toml`, and supports searching and
//! publishing against local or explicit HTTPS `wasmcp` registries.

use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    io::{self, Read},
    path::Path,
    process::ExitCode,
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    editor,
    plugin::{
        fetch_https_registry, next_flag_value, read_registry_file_bytes, sha256_hex, verify_sha256,
    },
};
use crate::Result;

const BUNDLED_WASM_REGISTRY: &str = include_str!("../../plugins/wasmcp-registry.json");
const WIT_INTERFACE: &str = "wasmcp:mcp-v20251125/tools@0.1.1";
const MANIFEST_LIMIT: usize = 128 * 1024;
const REGISTRY_LIMIT: usize = 1024 * 1024;
const MAX_COMPONENT_BYTES: u64 = 64 * 1024 * 1024;
const PLACEHOLDER_SHA256: &str = "0000000000000000000000000000000000000000000000000000000000000000";

const HELP: &str = r#"Usage: ssmcp plugin wasm COMMAND [OPTIONS]

  search [QUERY]                  Search bundled or external wasmcp registry
  inspect ID|MANIFEST [--fingerprint]
                                  Print a wasmcp manifest (from file or registry)
  init ID [WASM_FILE]             Print a wasmcp-tool manifest template (hashes WASM_FILE if given)
  validate MANIFEST [--check-file]
                                  Validate a wasmcp-tool manifest (and verify .wasm SHA-256)
  validate --registry-file FILE   Validate a wasmcp registry JSON file
  snippet MANIFEST [--disabled]   Render a [[tools.wasm]] TOML block for receiver.toml
  publish MANIFEST                Print validated wasmcp manifest JSON (no upload)
  publish MANIFEST --package      Print manifest, fingerprint, receiver.toml snippet & registry diff
  publish MANIFEST --into-registry FILE
                                  Validate and insert/update manifest in a local wasmcp registry JSON
  --registry-file FILE            Use a local wasmcp registry JSON file
  --registry-url HTTPS_URL        Fetch a read-only HTTPS wasmcp registry JSON (explicit opt-in)
  --registry-sha256 HEX           Verify SHA-256 of --registry-file or --registry-url
  --json                          Explicitly request normal JSON output"#;

const fn default_max_memory_mib() -> u32 {
    32
}

const fn default_timeout_ms() -> u64 {
    5_000
}

const fn default_fuel() -> u64 {
    50_000_000
}

const fn default_max_concurrency() -> usize {
    4
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WasmLimits {
    #[serde(default = "default_max_memory_mib")]
    max_memory_mib: u32,
    #[serde(default = "default_timeout_ms")]
    timeout_ms: u64,
    #[serde(default = "default_fuel")]
    fuel: u64,
    #[serde(default = "default_max_concurrency")]
    max_concurrency: usize,
}

impl Default for WasmLimits {
    fn default() -> Self {
        Self {
            max_memory_mib: default_max_memory_mib(),
            timeout_ms: default_timeout_ms(),
            fuel: default_fuel(),
            max_concurrency: default_max_concurrency(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WasmComponent {
    path: String,
    sha256: String,
    #[serde(default)]
    root_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    limits: Option<WasmLimits>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WasmManifest {
    schema_version: u32,
    kind: String,
    id: String,
    name: String,
    version: String,
    description: String,
    homepage: String,
    wit_interface: String,
    component: WasmComponent,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WasmRegistry {
    schema_version: u32,
    kind: String,
    plugins: Vec<WasmManifest>,
}

#[derive(Default)]
struct WasmOptions {
    fingerprint: bool,
    check_file: bool,
    disabled: bool,
    package: bool,
    registry_file: Option<String>,
    registry_url: Option<String>,
    registry_sha256: Option<String>,
    into_registry: Option<String>,
    operands: Vec<String>,
}

fn check_wasm_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(
            "wasmcp plugin id must be 1-64 ASCII alphanumeric, '_' or '-' characters".into(),
        );
    }
    Ok(())
}

fn check_sha256_lower(digest: &str) -> Result<()> {
    if digest.len() != 64
        || !digest
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return Err("component.sha256 must be 64 lowercase hexadecimal characters".into());
    }
    Ok(())
}

impl WasmManifest {
    fn validate(&self) -> Result<()> {
        if self.schema_version != 1 {
            return Err("unsupported wasmcp plugin schema_version (expected 1)".into());
        }
        if self.kind != "wasmcp-tool" {
            return Err("wasmcp plugin kind must be \"wasmcp-tool\"".into());
        }
        check_wasm_id(&self.id)?;
        if self.name.trim().is_empty()
            || self.name.len() > 128
            || self.name.chars().any(char::is_control)
            || self.description.trim().is_empty()
            || self.description.len() > 4096
            || self
                .description
                .chars()
                .any(|c| c.is_control() && c != '\n')
        {
            return Err("invalid wasmcp plugin name or description".into());
        }
        if self.version.is_empty()
            || self.version.len() > 64
            || !self
                .version
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-+".contains(&c))
        {
            return Err("wasmcp plugin version must be a nonempty version token".into());
        }
        let homepage =
            url::Url::parse(&self.homepage).map_err(|_| "invalid wasmcp plugin homepage")?;
        if homepage.scheme() != "https"
            || homepage.host_str().is_none()
            || !homepage.username().is_empty()
            || homepage.password().is_some()
            || self.homepage.len() > 2048
        {
            return Err("wasmcp plugin homepage must be an HTTPS URL without credentials".into());
        }
        if self.wit_interface != WIT_INTERFACE {
            return Err(format!("unsupported wit_interface (expected {WIT_INTERFACE:?})").into());
        }
        if self.component.path.trim().is_empty()
            || self.component.path.chars().any(char::is_control)
        {
            return Err(
                "component.path must be a non-empty path without control characters".into(),
            );
        }
        check_sha256_lower(&self.component.sha256)?;
        if let Some(prefix) = &self.component.prefix
            && (prefix.len() > 63
                || !prefix
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
        {
            return Err(
                "component.prefix must be at most 63 ASCII alphanumeric, '_' or '-' characters"
                    .into(),
            );
        }
        let limits = self.component.limits.clone().unwrap_or_default();
        if !(1..=256).contains(&limits.max_memory_mib) {
            return Err("component.limits.max_memory_mib must be in 1..=256".into());
        }
        if !(50..=60_000).contains(&limits.timeout_ms) {
            return Err("component.limits.timeout_ms must be in 50..=60000".into());
        }
        if !(10_000..=1_000_000_000).contains(&limits.fuel) {
            return Err("component.limits.fuel must be in 10000..=1000000000".into());
        }
        if !(1..=64).contains(&limits.max_concurrency) {
            return Err("component.limits.max_concurrency must be in 1..=64".into());
        }
        Ok(())
    }

    fn fingerprint(&self) -> Result<String> {
        let canonical = serde_json::to_vec(self)?;
        Ok(sha256_hex(&canonical))
    }

    fn receiver_toml(&self, enabled: bool) -> String {
        let limits = self.component.limits.clone().unwrap_or_default();
        let mut out = format!(
            "[[tools.wasm]]\nid = {:?}\npath = {:?}\nsha256 = {:?}\nenabled = {}\nroot_only = {}\n",
            self.id, self.component.path, self.component.sha256, enabled, self.component.root_only
        );
        if let Some(prefix) = &self.component.prefix
            && !prefix.is_empty()
        {
            out.push_str(&format!("prefix = {prefix:?}\n"));
        }
        out.push_str(&format!(
            "max_memory_mib = {}\ntimeout_ms = {}\nfuel = {}\nmax_concurrency = {}\n",
            limits.max_memory_mib, limits.timeout_ms, limits.fuel, limits.max_concurrency
        ));
        out
    }
}

fn read_manifest_file(path: &Path) -> Result<WasmManifest> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.file_type().is_file() {
        return Err("wasmcp manifest path must be a regular file".into());
    }
    if meta.len() as usize > MANIFEST_LIMIT {
        return Err("wasmcp manifest exceeds size limit".into());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MANIFEST_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MANIFEST_LIMIT {
        return Err("wasmcp manifest exceeds size limit".into());
    }
    let manifest: WasmManifest = serde_json::from_slice(&bytes)
        .map_err(|error| format!("invalid wasmcp manifest JSON: {error}"))?;
    manifest.validate()?;
    Ok(manifest)
}

fn hash_wasm_file(path: &Path) -> Result<String> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.file_type().is_file() {
        return Err("wasm component path must be a regular file".into());
    }
    if meta.len() > MAX_COMPONENT_BYTES {
        return Err("wasm component exceeds 64 MiB size limit".into());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_COMPONENT_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_COMPONENT_BYTES {
        return Err("wasm component exceeds 64 MiB size limit".into());
    }
    Ok(sha256_hex(&bytes))
}

fn parse_wasm_registry_bytes(
    bytes: &[u8],
    label: &str,
) -> Result<(WasmRegistry, BTreeMap<String, WasmManifest>)> {
    if bytes.len() > REGISTRY_LIMIT {
        return Err(format!("{label} wasmcp registry exceeds 1 MiB size limit").into());
    }
    let registry: WasmRegistry = serde_json::from_slice(bytes)
        .map_err(|error| format!("invalid {label} wasmcp registry JSON: {error}"))?;
    if registry.schema_version != 1 || registry.kind != "wasmcp-registry" {
        return Err(format!("unsupported {label} wasmcp registry schema or kind").into());
    }
    let mut map = BTreeMap::new();
    for plugin in &registry.plugins {
        plugin.validate()?;
        if map.insert(plugin.id.clone(), plugin.clone()).is_some() {
            return Err(format!(
                "duplicate wasmcp plugin id {:?} in {label} registry",
                plugin.id
            )
            .into());
        }
    }
    Ok((registry, map))
}

fn load_wasm_registry(
    options: &WasmOptions,
) -> Result<(BTreeMap<String, WasmManifest>, &'static str)> {
    if let Some(path) = &options.registry_file {
        let bytes = read_registry_file_bytes(Path::new(path))?;
        if let Some(expected) = &options.registry_sha256 {
            verify_sha256(&bytes, expected)?;
        }
        return Ok((parse_wasm_registry_bytes(&bytes, "file")?.1, "file"));
    }
    if let Some(url) = &options.registry_url {
        let bytes = fetch_https_registry(url)?;
        if let Some(expected) = &options.registry_sha256 {
            verify_sha256(&bytes, expected)?;
        }
        return Ok((parse_wasm_registry_bytes(&bytes, "url")?.1, "url"));
    }
    Ok((
        parse_wasm_registry_bytes(BUNDLED_WASM_REGISTRY.as_bytes(), "bundled")?.1,
        "bundled",
    ))
}

fn wasm_summary(manifest: &WasmManifest) -> Value {
    json!({
        "id": manifest.id,
        "name": manifest.name,
        "version": manifest.version,
        "description": manifest.description,
        "homepage": manifest.homepage,
        "kind": manifest.kind,
        "wit_interface": manifest.wit_interface,
        "component_sha256": manifest.component.sha256,
        "root_only": manifest.component.root_only,
        "prefix": manifest.component.prefix,
        "fingerprint": manifest.fingerprint().ok(),
        "sandboxed": true
    })
}

fn search_rank(manifest: &WasmManifest, query: &str) -> Option<u8> {
    if query.is_empty() {
        return Some(0);
    }
    let id = manifest.id.to_ascii_lowercase();
    let name = manifest.name.to_ascii_lowercase();
    let description = manifest.description.to_ascii_lowercase();
    let haystack = format!("{id} {name} {description} {}", manifest.wit_interface);
    if !query
        .split_whitespace()
        .all(|token| haystack.contains(token))
    {
        return None;
    }
    if id == query {
        Some(0)
    } else if id.starts_with(query) {
        Some(1)
    } else if name.contains(query) {
        Some(2)
    } else {
        Some(3)
    }
}

fn parse_options(action: &str, args: &[OsString]) -> Result<WasmOptions> {
    let mut opts = WasmOptions::default();
    let mut positional = false;
    let mut index = 0;
    while index < args.len() {
        let arg = args[index]
            .to_str()
            .ok_or("plugin arguments must be UTF-8")?;
        match arg {
            _ if positional => opts.operands.push(arg.to_owned()),
            "--" => positional = true,
            "--json" => {}
            "--fingerprint" if action == "inspect" && !opts.fingerprint => opts.fingerprint = true,
            "--check-file" if action == "validate" && !opts.check_file => opts.check_file = true,
            "--disabled" if action == "snippet" && !opts.disabled => opts.disabled = true,
            "--package" if action == "publish" && !opts.package && opts.into_registry.is_none() => {
                opts.package = true;
            }
            "--into-registry"
                if action == "publish" && opts.into_registry.is_none() && !opts.package =>
            {
                opts.into_registry = Some(next_flag_value(args, &mut index, "--into-registry")?);
            }
            "--registry-file"
                if matches!(action, "search" | "inspect" | "publish" | "validate")
                    && opts.registry_file.is_none()
                    && opts.registry_url.is_none() =>
            {
                opts.registry_file = Some(next_flag_value(args, &mut index, "--registry-file")?);
            }
            "--registry-url"
                if matches!(action, "search" | "inspect" | "publish")
                    && opts.registry_url.is_none()
                    && opts.registry_file.is_none() =>
            {
                opts.registry_url = Some(next_flag_value(args, &mut index, "--registry-url")?);
            }
            "--registry-sha256"
                if matches!(action, "search" | "inspect" | "publish" | "validate")
                    && opts.registry_sha256.is_none() =>
            {
                opts.registry_sha256 =
                    Some(next_flag_value(args, &mut index, "--registry-sha256")?);
            }
            flag if flag.starts_with('-') => {
                return Err(format!("unknown plugin wasm option {flag:?}").into());
            }
            operand => opts.operands.push(operand.to_owned()),
        }
        index += 1;
    }
    if opts.registry_sha256.is_some() && opts.registry_file.is_none() && opts.registry_url.is_none()
    {
        return Err("--registry-sha256 requires --registry-file or --registry-url".into());
    }
    let count = opts.operands.len();
    let expected = match action {
        "search" => count <= 1,
        "init" => (1..=2).contains(&count),
        "validate" => {
            if opts.registry_file.is_some() {
                count == 0 && !opts.check_file
            } else {
                count == 1
            }
        }
        "inspect" | "snippet" | "publish" => count == 1,
        _ => return Err("unknown plugin wasm command; use ssmcp plugin wasm --help".into()),
    };
    if !expected {
        return Err("wrong number of plugin wasm arguments; use ssmcp plugin wasm --help".into());
    }
    Ok(opts)
}

pub(super) fn command(args: &[OsString]) -> Result<ExitCode> {
    if args.is_empty() || matches!(args, [arg] if arg == "-h" || arg == "--help") {
        println!("{HELP}");
        return Ok(ExitCode::SUCCESS);
    }
    let action = args[0].to_str().ok_or("plugin arguments must be UTF-8")?;
    let opts = parse_options(action, &args[1..])?;
    let output = match action {
        "search" => {
            let (registry, source) = load_wasm_registry(&opts)?;
            let query = opts
                .operands
                .first()
                .map_or(String::new(), |s| s.trim().to_ascii_lowercase());
            let mut matched: Vec<(u8, &WasmManifest)> = registry
                .values()
                .filter_map(|m| search_rank(m, &query).map(|rank| (rank, m)))
                .collect();
            matched.sort_by(|(a_rank, a), (b_rank, b)| a_rank.cmp(b_rank).then(a.id.cmp(&b.id)));
            let plugins: Vec<Value> = matched.into_iter().map(|(_, m)| wasm_summary(m)).collect();
            json!({
                "plugins": plugins,
                "total": plugins.len(),
                "source": source
            })
        }
        "inspect" => {
            let operand = &opts.operands[0];
            let manifest = if opts.registry_file.is_some() || opts.registry_url.is_some() {
                check_wasm_id(operand)?;
                let (registry, _) = load_wasm_registry(&opts)?;
                registry
                    .get(operand)
                    .cloned()
                    .ok_or("wasmcp plugin is not in the selected registry")?
            } else if Path::new(operand).exists() {
                read_manifest_file(Path::new(operand))?
            } else {
                check_wasm_id(operand)?;
                let (registry, _) = load_wasm_registry(&opts)?;
                registry
                    .get(operand)
                    .cloned()
                    .ok_or("wasmcp plugin is not in the bundled registry and file does not exist")?
            };
            if opts.fingerprint {
                json!({"fingerprint": manifest.fingerprint()?, "manifest": manifest})
            } else {
                serde_json::to_value(manifest)?
            }
        }
        "init" => {
            let id = &opts.operands[0];
            check_wasm_id(id)?;
            let (component_path, sha256) = if let Some(wasm_file) = opts.operands.get(1) {
                let digest = hash_wasm_file(Path::new(wasm_file))?;
                (wasm_file.clone(), digest)
            } else {
                (format!("{id}.wasm"), PLACEHOLDER_SHA256.to_owned())
            };
            serde_json::to_value(WasmManifest {
                schema_version: 1,
                kind: "wasmcp-tool".into(),
                id: id.clone(),
                name: id.clone(),
                version: "0.1.0".into(),
                description: "Describe the sandboxed server-side wasmcp tool plugin.".into(),
                homepage: "https://example.com/".into(),
                wit_interface: WIT_INTERFACE.into(),
                component: WasmComponent {
                    path: component_path,
                    sha256,
                    root_only: false,
                    prefix: Some(format!("{id}_")),
                    limits: Some(WasmLimits::default()),
                },
            })?
        }
        "validate" => {
            if let Some(reg_path) = &opts.registry_file {
                let bytes = read_registry_file_bytes(Path::new(reg_path))?;
                let digest = if let Some(expected) = &opts.registry_sha256 {
                    verify_sha256(&bytes, expected)?
                } else {
                    sha256_hex(&bytes)
                };
                let (parsed, map) = parse_wasm_registry_bytes(&bytes, "file")?;
                let ids: Vec<&str> = parsed.plugins.iter().map(|p| p.id.as_str()).collect();
                json!({
                    "valid": true,
                    "schema_version": parsed.schema_version,
                    "kind": parsed.kind,
                    "count": map.len(),
                    "sha256": digest,
                    "ids": ids
                })
            } else {
                let manifest_path = Path::new(&opts.operands[0]);
                let manifest = read_manifest_file(manifest_path)?;
                if opts.check_file {
                    let comp = Path::new(&manifest.component.path);
                    let resolved = if comp.is_relative() {
                        manifest_path
                            .parent()
                            .unwrap_or_else(|| Path::new("."))
                            .join(comp)
                    } else {
                        comp.to_path_buf()
                    };
                    let actual = hash_wasm_file(&resolved)?;
                    if actual != manifest.component.sha256 {
                        return Err(format!(
                            "component SHA-256 mismatch for {}: expected {}, got {}",
                            resolved.display(),
                            manifest.component.sha256,
                            actual
                        )
                        .into());
                    }
                }
                json!({
                    "valid": true,
                    "kind": manifest.kind,
                    "id": manifest.id,
                    "version": manifest.version,
                    "fingerprint": manifest.fingerprint()?,
                    "sha256": manifest.component.sha256,
                    "file_checked": opts.check_file
                })
            }
        }
        "snippet" => {
            let manifest = read_manifest_file(Path::new(&opts.operands[0]))?;
            json!({
                "id": manifest.id,
                "version": manifest.version,
                "fingerprint": manifest.fingerprint()?,
                "enabled": !opts.disabled,
                "toml": manifest.receiver_toml(!opts.disabled)
            })
        }
        "publish" => {
            let manifest = read_manifest_file(Path::new(&opts.operands[0]))?;
            if let Some(target_path) = &opts.into_registry {
                let target = Path::new(target_path);
                let mut reg = match fs::symlink_metadata(target) {
                    Ok(meta) => {
                        if !meta.file_type().is_file() {
                            return Err("target wasmcp registry path must be a regular file".into());
                        }
                        let bytes = read_registry_file_bytes(target)?;
                        parse_wasm_registry_bytes(&bytes, "target")?.0
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => WasmRegistry {
                        schema_version: 1,
                        kind: "wasmcp-registry".into(),
                        plugins: Vec::new(),
                    },
                    Err(error) => return Err(error.into()),
                };
                let mut previous_version = None;
                let mut changed = true;
                if let Some(existing) = reg.plugins.iter_mut().find(|p| p.id == manifest.id) {
                    previous_version = Some(existing.version.clone());
                    if *existing == manifest {
                        changed = false;
                    } else {
                        *existing = manifest.clone();
                    }
                } else {
                    reg.plugins.push(manifest.clone());
                }
                let mut serialized = serde_json::to_string_pretty(&reg)?;
                serialized.push('\n');
                parse_wasm_registry_bytes(serialized.as_bytes(), "updated")?;
                if changed {
                    if let Some(parent) = target.parent()
                        && !parent.as_os_str().is_empty()
                    {
                        fs::create_dir_all(parent)?;
                    }
                    editor::replace(target, &serialized)?;
                }
                json!({
                    "action": "publish-wasm-into-registry",
                    "id": manifest.id,
                    "version": manifest.version,
                    "previous_version": previous_version,
                    "fingerprint": manifest.fingerprint()?,
                    "registry_path": target,
                    "changed": changed,
                    "count": reg.plugins.len()
                })
            } else if opts.package {
                let (registry, source) = load_wasm_registry(&opts)?;
                let existing = registry.get(&manifest.id);
                let status = match existing {
                    None => "new",
                    Some(old) if old == &manifest => "unchanged",
                    Some(_) => "update",
                };
                json!({
                    "manifest": manifest,
                    "fingerprint": manifest.fingerprint()?,
                    "component_sha256": manifest.component.sha256,
                    "receiver_toml": manifest.receiver_toml(false),
                    "registry_source": source,
                    "registry_status": status,
                    "existing_version": existing.map(|m| m.version.as_str())
                })
            } else {
                serde_json::to_value(manifest)?
            }
        }
        _ => unreachable!("validated plugin wasm action"),
    };
    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_wasm_registry_and_agent_hub_template_validate() {
        let (_, map) = parse_wasm_registry_bytes(BUNDLED_WASM_REGISTRY.as_bytes(), "bundled")
            .expect("bundled wasmcp registry");
        assert!(map.is_empty());

        let template = include_str!("../../plugins/agent-hub/manifest.template.json");
        let manifest: WasmManifest = serde_json::from_str(template).expect("agent-hub template");
        manifest.validate().expect("valid agent-hub manifest");
        let snippet = manifest.receiver_toml(false);
        assert!(snippet.contains("[[tools.wasm]]"));
        assert!(snippet.contains("id = \"agent-hub\""));
        assert!(snippet.contains("enabled = false"));
    }

    #[test]
    fn wasm_manifest_rejects_bad_limits_wit_and_sha() {
        let base: WasmManifest = serde_json::from_str(include_str!(
            "../../plugins/agent-hub/manifest.template.json"
        ))
        .unwrap();
        let mut bad_wit = base.clone();
        bad_wit.wit_interface = "wasmcp:other/tools@0.1.0".into();
        assert!(bad_wit.validate().is_err());

        let mut bad_sha = base.clone();
        bad_sha.component.sha256 = "not-hex".into();
        assert!(bad_sha.validate().is_err());

        let mut bad_mem = base;
        bad_mem.component.limits.as_mut().unwrap().max_memory_mib = 512;
        assert!(bad_mem.validate().is_err());
    }
}
