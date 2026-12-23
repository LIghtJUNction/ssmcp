//! One file tree shared by the shell, local FUSE and remote filesystem clients.
#[path = "filesystem/downstream.rs"]
mod downstream;

use super::{
    GUIDE_PATH, LEGACY_GUIDE_PATH, Proxy, is_guide_file, is_guide_path, shell::SKILLS, skills,
};
use crate::{
    Result,
    config::{
        Mount, Mounts,
        native::{self, NativeMount},
    },
};
use downstream::Downstream;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Filesystem {
    providers: BTreeMap<String, Provider>,
}
struct Provider {
    session: Downstream,
    files: BTreeMap<String, ProviderFile>,
    refreshed: Instant,
}
#[derive(Clone)]
enum ProviderFile {
    Tool(Value),
    Resource(Value),
}

pub(super) fn node(path: &str, kind: &str, mode: u16) -> Value {
    json!({"path":path,"name":path.rsplit('/').next().unwrap_or(""),
        "kind":kind,"mode":format!("{mode:04o}")})
}

pub(super) fn bits(value: &Value) -> Result<u16> {
    let text = value["mode"].as_str().ok_or("file mode is missing")?;
    u16::from_str_radix(text, 8).map_err(Into::into)
}

pub(super) fn require(value: &Value, permission: u16) -> Result<()> {
    if bits(value)? & permission == permission {
        Ok(())
    } else {
        Err(format!(
            "permission denied: {}",
            value["path"].as_str().unwrap_or("/")
        )
        .into())
    }
}

pub(super) fn parent(path: &str) -> &str {
    &path[..path.rfind('/').unwrap_or(0).max(1)]
}

pub(super) fn native_target<'a, 'p>(
    proxy: &'a Proxy,
    path: &'p str,
) -> Option<(&'a Arc<NativeMount>, &'p str)> {
    if is_guide_path(path) {
        return None;
    }
    let mut at = path;
    loop {
        match proxy.mounts.get(at).map(Mount::unrestricted) {
            Some(Mount::Native(mount)) => {
                return Some((mount, path[at.len()..].trim_start_matches('/')));
            }
            Some(_) => return None,
            None => {}
        }
        if at == "/" {
            return None;
        }
        at = parent(at);
    }
}

fn source_target<'a, 'p>(
    mounts: &'a Mounts,
    path: &'p str,
) -> Option<(&'a str, &'a Mount, &'p str)> {
    let mut at = path;
    loop {
        if let Some((key, mount)) = mounts.get_key_value(at) {
            return Some((key, mount, path[at.len()..].trim_start_matches('/')));
        }
        if at == "/" {
            return None;
        }
        at = parent(at);
    }
}

// Encode only characters that cannot be unambiguous path components. Literal '%' is
// encoded as well, so no two upstream names can resolve to the same executable.
fn filename(name: &str) -> Result<String> {
    if name.is_empty() {
        return Err("upstream file name is empty".into());
    }
    let mut result = String::new();
    for ch in name.chars() {
        if ch.is_control() || matches!(ch, '/' | '\\' | ':' | '%') {
            let mut bytes = [0; 4];
            for byte in ch.encode_utf8(&mut bytes).as_bytes() {
                use std::fmt::Write;
                write!(&mut result, "%{byte:02X}")?;
            }
        } else {
            result.push(ch);
        }
    }
    if result == "." || result == ".." || result.starts_with(".ssmcp-edit-") {
        result = result.replacen('.', "%2E", 1);
    }
    if !native::valid_segment(&result) {
        return Err("invalid upstream filename".into());
    }
    Ok(result)
}

fn cap(mounts: &Mounts, path: &str, mut value: Value) -> Result<Value> {
    // A directory's mode controls that directory. It is not inherited by files:
    // x on an ancestor permits lookup, not execution of all its descendants.
    if let Some(mount) = mounts.get(path) {
        value["mode"] = json!(format!("{:04o}", bits(&value)? & mount.mode()));
    }
    Ok(value)
}

impl Filesystem {
    async fn provider(
        &mut self,
        proxy: &Arc<Proxy>,
        path: &str,
        refresh: bool,
    ) -> Result<&mut Provider> {
        if self
            .providers
            .get(path)
            .is_some_and(|provider| provider.session.validate_mount(proxy).is_err())
        {
            self.providers.remove(path);
        }
        if !self.providers.contains_key(path) {
            let session = Downstream::connect(proxy, path.to_owned()).await?;
            self.providers.insert(
                path.into(),
                Provider {
                    session,
                    files: BTreeMap::new(),
                    refreshed: Instant::now() - Duration::from_secs(60),
                },
            );
        }
        let provider = self.providers.get_mut(path).expect("inserted provider");
        let refreshed: Result<()> = async {
            if refresh || provider.refreshed.elapsed() >= Duration::from_secs(5) {
                let mut files = BTreeMap::new();
                for tool in provider
                    .session
                    .tools()
                    .await?
                    .as_array()
                    .ok_or("invalid tool list")?
                {
                    let name = filename(tool["name"].as_str().ok_or("tool has no name")?)?;
                    if files
                        .insert(name, ProviderFile::Tool(tool.clone()))
                        .is_some()
                    {
                        return Err("upstream advertises duplicate filenames".into());
                    }
                }
                for resource in provider.session.resources().await? {
                    let original = resource["name"]
                        .as_str()
                        .or_else(|| resource["uri"].as_str())
                        .ok_or("resource has no name or URI")?;
                    let mut name = filename(original)?;
                    if files.contains_key(&name) {
                        name = filename(resource["uri"].as_str().ok_or("resource has no URI")?)?;
                    }
                    if files
                        .insert(name, ProviderFile::Resource(resource))
                        .is_some()
                    {
                        return Err("upstream advertises duplicate filenames".into());
                    }
                }
                provider.files = files;
                provider.refreshed = Instant::now();
            }
            Ok(())
        }
        .await;
        if let Err(error) = refreshed {
            self.providers.remove(path);
            return Err(error);
        }
        Ok(self.providers.get_mut(path).expect("retained provider"))
    }

    async fn unchecked(
        &mut self,
        proxy: &Arc<Proxy>,
        mounts: &Mounts,
        path: &str,
    ) -> Result<Value> {
        if is_guide_file(path) {
            let mut value = node(path, "file", 0o444);
            value["size"] = json!(SKILLS.len());
            return Ok(value);
        }
        if skills::under_catalog(path) {
            if skills::directory(path) {
                return Ok(node(path, "directory", 0o555));
            }
            let text = skills::document(path).ok_or("file not found")?;
            let mut value = node(path, "file", 0o444);
            value["size"] = json!(text.len());
            return Ok(value);
        }
        if let Some((native, relative)) = native_target(proxy, path) {
            let native = native.clone();
            let relative = relative.to_owned();
            let info = tokio::task::spawn_blocking(move || native.info(&relative)).await??;
            let mut value = serde_json::to_value(info)?;
            value["path"] = json!(path);
            value["name"] = json!(path.rsplit('/').next().unwrap_or(""));
            return cap(mounts, path, value);
        }
        let Some((base, mount, tail)) = source_target(mounts, path) else {
            if path == "/" {
                return Ok(node(path, "directory", 0o555));
            }
            return Err("file not found".into());
        };
        if tail.is_empty() {
            let value = match mount.unrestricted() {
                Mount::Native(_) => return Err("file is not available in this namespace".into()),
                _ => node(path, "directory", 0o555),
            };
            return cap(mounts, path, value);
        }
        match mount.resolve()? {
            Mount::Http { .. } | Mount::Stdio(_) => {
                if tail.contains('/') {
                    return Err("not a directory".into());
                }
                let provider = self.provider(proxy, base, false).await?;
                match provider.files.get(tail).ok_or("file not found")? {
                    ProviderFile::Tool(descriptor) => descriptor_node(path, descriptor),
                    ProviderFile::Resource(descriptor) => {
                        let mut value = node(path, "file", 0o444);
                        for key in ["mimeType", "size"] {
                            if let Some(field) = descriptor.get(key) {
                                value[key] = field.clone();
                            }
                        }
                        Ok(value)
                    }
                }
            }
            Mount::Network(policy) if tail == "policy.json" => {
                let mut value = node(path, "file", 0o444);
                value["size"] = json!(serde_json::to_vec_pretty(policy.as_ref())?.len());
                Ok(value)
            }
            _ => Err("file not found".into()),
        }
    }

    pub(super) async fn ancestors(
        &mut self,
        proxy: &Arc<Proxy>,
        mounts: &Mounts,
        path: &str,
    ) -> Result<()> {
        let mut ancestors = Vec::new();
        let mut at = path;
        while at != "/" {
            at = parent(at);
            ancestors.push(at);
        }
        for ancestor in ancestors.into_iter().rev() {
            let info = self.unchecked(proxy, mounts, ancestor).await?;
            if info["kind"] != "directory" {
                return Err("not a directory".into());
            }
            require(&info, 0o100)?;
        }
        Ok(())
    }

    pub(super) async fn stat(
        &mut self,
        proxy: &Arc<Proxy>,
        mounts: &Mounts,
        path: &str,
    ) -> Result<Value> {
        self.ancestors(proxy, mounts, path).await?;
        self.unchecked(proxy, mounts, path).await
    }

    pub(super) async fn check(
        &mut self,
        proxy: &Arc<Proxy>,
        mounts: &Mounts,
        path: &str,
        permission: u16,
    ) -> Result<Value> {
        let value = self.stat(proxy, mounts, path).await?;
        require(&value, permission)?;
        Ok(value)
    }

    pub(super) async fn list(
        &mut self,
        proxy: &Arc<Proxy>,
        mounts: &Mounts,
        path: &str,
    ) -> Result<Value> {
        let mut value = self.stat(proxy, mounts, path).await?;
        if value["kind"] == "file" {
            value["entries"] = json!([value.clone()]);
            return Ok(value);
        }
        require(&value, 0o500)?;
        let mut entries = BTreeMap::<String, Value>::new();
        if let Some((native, relative)) = native_target(proxy, path) {
            let native = native.clone();
            let relative = relative.to_owned();
            for (name, info) in
                tokio::task::spawn_blocking(move || native.entries(&relative)).await??
            {
                let child = join(path, &name);
                let mut entry = serde_json::to_value(info)?;
                entry["name"] = json!(name);
                entry["path"] = json!(child);
                entries.insert(name, cap(mounts, &child, entry)?);
            }
        } else if let Some(mount) = mounts.get(path) {
            match mount.resolve()? {
                Mount::Http { .. } | Mount::Stdio(_) => {
                    let provider = self.provider(proxy, path, true).await?;
                    for (name, file) in &provider.files {
                        let child = join(path, name);
                        let info = match file {
                            ProviderFile::Tool(descriptor) => descriptor_node(&child, descriptor)?,
                            ProviderFile::Resource(descriptor) => {
                                let mut value = node(&child, "file", 0o444);
                                for key in ["mimeType", "size"] {
                                    if let Some(field) = descriptor.get(key) {
                                        value[key] = field.clone();
                                    }
                                }
                                value
                            }
                        };
                        entries.insert(name.clone(), info);
                    }
                }
                Mount::Network(policy) => {
                    let mut entry = node(&join(path, "policy.json"), "file", 0o444);
                    entry["size"] = json!(serde_json::to_vec_pretty(policy.as_ref())?.len());
                    entries.insert("policy.json".into(), entry);
                }
                _ => {}
            }
        }
        let prefix = if path == "/" {
            "/".into()
        } else {
            format!("{path}/")
        };
        for child in mounts.keys().filter(|child| child.starts_with(&prefix)) {
            let name = &child[prefix.len()..];
            if name.is_empty() || name.contains('/') {
                continue;
            }
            let info = self.unchecked(proxy, mounts, child).await;
            if info.is_err()
                && matches!(mounts[child].unrestricted(), Mount::Native(native) if native.temporary_unavailable())
            {
                continue;
            }
            entries.insert(name.into(), info?);
        }
        if path == "/" {
            // A native root or provider may also advertise the old guide name.
            entries.remove(LEGACY_GUIDE_PATH.trim_start_matches('/'));
            entries.insert(
                GUIDE_PATH.trim_start_matches('/').into(),
                self.unchecked(proxy, mounts, GUIDE_PATH).await?,
            );
            entries.insert(
                skills::ROOT.trim_start_matches('/').into(),
                self.unchecked(proxy, mounts, skills::ROOT).await?,
            );
        }
        if let Some(children) = skills::children(path) {
            for name in children {
                let child = join(path, name);
                entries.insert(name.into(), self.unchecked(proxy, mounts, &child).await?);
            }
        }
        value["entries"] = json!(entries.into_values().collect::<Vec<_>>());
        Ok(value)
    }

    pub(super) async fn read(
        &mut self,
        proxy: &Arc<Proxy>,
        mounts: &Mounts,
        path: &str,
        range: Option<(u64, usize)>,
    ) -> Result<native::ReadChunk> {
        let info = self.check(proxy, mounts, path, 0o400).await?;
        if info["kind"] != "file" {
            return Err("is a directory".into());
        }
        if let Some((native, relative)) = native_target(proxy, path) {
            let native = native.clone();
            let relative = relative.to_owned();
            return Ok(tokio::task::spawn_blocking(move || match range {
                Some((offset, limit)) => native.read_range(&relative, offset, limit),
                None => native.read(&relative).map(|bytes| native::ReadChunk {
                    size: bytes.len() as u64,
                    bytes,
                    offset: 0,
                }),
            })
            .await??);
        }
        let bytes = if is_guide_file(path) {
            SKILLS.as_bytes().to_vec()
        } else if let Some(text) = skills::document(path) {
            text.as_bytes().to_vec()
        } else {
            let (base, mount, tail) = source_target(mounts, path).ok_or("file not found")?;
            match mount.resolve()? {
                Mount::Http { .. } | Mount::Stdio(_) => {
                    let provider = self.provider(proxy, base, false).await?;
                    match provider.files.get(tail).ok_or("file not found")?.clone() {
                        ProviderFile::Tool(descriptor) => serde_json::to_vec_pretty(&descriptor)?,
                        ProviderFile::Resource(descriptor) => {
                            provider
                                .session
                                .read_resource(
                                    descriptor["uri"].as_str().ok_or("resource has no URI")?,
                                )
                                .await?
                        }
                    }
                }
                Mount::Network(policy) if tail == "policy.json" => {
                    serde_json::to_vec_pretty(policy.as_ref())?
                }
                _ => return Err("file not found".into()),
            }
        };
        if let Some((offset, limit)) = range {
            Ok(native::read_range(
                std::io::Cursor::new(&bytes),
                bytes.len() as u64,
                offset,
                limit,
            )?)
        } else {
            if bytes.len() > native::FILE_LIMIT {
                return Err("file exceeds 256 KiB; use a ranged read".into());
            }
            Ok(native::ReadChunk {
                size: bytes.len() as u64,
                bytes,
                offset: 0,
            })
        }
    }

    pub(super) async fn execute(
        &mut self,
        proxy: &Arc<Proxy>,
        mounts: &Mounts,
        path: &str,
        cwd: &str,
        arguments: Value,
    ) -> Result<Value> {
        if !arguments.is_object() {
            return Err("arguments must be a JSON object".into());
        }
        let info = self.check(proxy, mounts, path, 0o100).await?;
        if info["kind"] != "file" {
            return Err("is a directory; use cd or ls".into());
        }
        if let Some((native, relative)) = native_target(proxy, path) {
            let working = if let Some((directory, tail)) = native_target(proxy, cwd) {
                let info = self.check(proxy, mounts, cwd, 0o100).await?;
                if info["kind"] != "directory" {
                    return Err("working directory is not a directory".into());
                }
                Some(directory.working_directory(tail)?)
            } else {
                None
            };
            return if let Some(working) = working {
                native
                    .execute_in(
                        relative,
                        &arguments,
                        &proxy.transports.cli_permits,
                        Some(working),
                    )
                    .await
            } else {
                native
                    .execute(relative, &arguments, &proxy.transports.cli_permits)
                    .await
            };
        }
        let (base, mount, tail) = source_target(mounts, path).ok_or("file not found")?;
        match mount.resolve()? {
            Mount::Http { .. } | Mount::Stdio(_) => {
                let provider = self.provider(proxy, base, false).await?;
                let Some(ProviderFile::Tool(descriptor)) = provider.files.get(tail) else {
                    return Err("file is not executable".into());
                };
                let tool = descriptor["name"]
                    .as_str()
                    .ok_or("tool has no name")?
                    .to_owned();
                // Never retry a call automatically: execution may have side effects.
                let result = provider.session.call(&tool, arguments).await;
                if result.is_err() {
                    self.providers.remove(base);
                }
                result.or_else(downstream::tool_failure)
            }
            _ => Err("file is not executable".into()),
        }
    }
}

fn descriptor_node(path: &str, descriptor: &Value) -> Result<Value> {
    let mut value = node(path, "file", 0o555);
    value["size"] = json!(serde_json::to_vec_pretty(descriptor)?.len());
    // File content is read through the r-gated read operation. Exposing the
    // descriptor through stat/list would disclose it to execute-only callers.
    value["mimeType"] = json!("application/vnd.ssmcp.executable+json");
    Ok(value)
}

fn join(parent: &str, name: &str) -> String {
    if parent == "/" {
        format!("/{name}")
    } else {
        format!("{parent}/{name}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn executable_metadata_does_not_disclose_file_contents() {
        let info = descriptor_node(
            "/tools/run",
            &json!({
                "name":"run",
                "description":"private instructions",
                "inputSchema":{"type":"object","properties":{"secret":{"const":"private"}}},
                "outputSchema":{"type":"string"}
            }),
        )
        .unwrap();
        assert_eq!(info["kind"], "file");
        assert_eq!(info["mimeType"], "application/vnd.ssmcp.executable+json");
        assert!(info["size"].as_u64().unwrap() > 0);
        for key in ["description", "inputSchema", "outputSchema"] {
            assert!(info.get(key).is_none(), "{key} belongs to read, not stat");
        }
    }

    #[test]
    fn upstream_names_are_injective_path_components() {
        let names = [
            "a/b",
            "a%2Fb",
            ".",
            "..",
            "a:b",
            "a\\b",
            "正常文件",
            ".ssmcp-edit-temp",
        ];
        let mut files = std::collections::BTreeSet::new();
        for name in names {
            let file = filename(name).unwrap();
            assert!(native::valid_segment(&file));
            assert!(files.insert(file));
        }
    }
}
