//! Sandboxed server-side `wasmcp` (WebAssembly Component Model) meta-tool host.
//!
//! Loads standard `wasmcp:mcp-v20251125/tools@0.1.1` components into a default-deny
//! Wasmtime sandbox (no filesystem, no network sockets, no host environment, bounded
//! linear memory, bounded fuel, and wall-clock epoch timeout).

use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Result;

const MAX_PLUGIN_ID_LEN: usize = 64;
const MAX_TOOL_NAME_LEN: usize = 64;
const MIN_MEMORY_MIB: u32 = 1;
const MAX_MEMORY_MIB: u32 = 256;
const DEFAULT_MEMORY_MIB: u32 = 32;
const MIN_TIMEOUT_MS: u64 = 50;
const MAX_TIMEOUT_MS: u64 = 60_000;
const DEFAULT_TIMEOUT_MS: u64 = 5_000;
const MIN_FUEL: u64 = 10_000;
const MAX_FUEL: u64 = 1_000_000_000;
const DEFAULT_FUEL: u64 = 50_000_000;
const MIN_CONCURRENCY: usize = 1;
const MAX_CONCURRENCY: usize = 64;
const DEFAULT_CONCURRENCY: usize = 4;
const EPOCH_TICK_MS: u64 = 50;
const MAX_TOOL_PAGES: usize = 16;
const MAX_COMPONENT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_OUTPUT_BYTES: usize = 2 * 1024 * 1024;

const fn default_enabled() -> bool {
    true
}

const fn default_max_memory_mib() -> u32 {
    DEFAULT_MEMORY_MIB
}

const fn default_timeout_ms() -> u64 {
    DEFAULT_TIMEOUT_MS
}

const fn default_fuel() -> u64 {
    DEFAULT_FUEL
}

const fn default_max_concurrency() -> usize {
    DEFAULT_CONCURRENCY
}

/// Configuration for a single server-side `wasmcp` WebAssembly component plugin.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WasmPluginConfig {
    pub(crate) id: String,
    pub(crate) path: PathBuf,
    #[serde(default = "default_enabled")]
    pub(crate) enabled: bool,
    #[serde(default)]
    #[cfg_attr(target_os = "android", allow(dead_code))]
    pub(crate) root_only: bool,
    pub(crate) sha256: Option<String>,
    pub(crate) prefix: Option<String>,
    #[serde(default = "default_max_memory_mib")]
    pub(crate) max_memory_mib: u32,
    #[serde(default = "default_timeout_ms")]
    pub(crate) timeout_ms: u64,
    #[serde(default = "default_fuel")]
    pub(crate) fuel: u64,
    #[serde(default = "default_max_concurrency")]
    pub(crate) max_concurrency: usize,
}

impl WasmPluginConfig {
    /// Resolve relative component paths against `base`.
    pub(crate) fn resolve_relative(&mut self, base: &Path) {
        if self.path.is_relative() {
            self.path = base.join(&self.path);
        }
    }

    fn validate_fields(&self) -> Result<()> {
        if self.id.is_empty()
            || self.id.len() > MAX_PLUGIN_ID_LEN
            || !self
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(format!(
                "invalid tools.wasm id '{}': must be 1-{MAX_PLUGIN_ID_LEN} ASCII alphanumeric, '_' or '-' characters",
                self.id
            )
            .into());
        }
        if self.path.as_os_str().is_empty() {
            return Err(format!("tools.wasm '{}': path must not be empty", self.id).into());
        }
        if let Some(expected) = self.sha256.as_deref()
            && (expected.len() != 64
                || !expected
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
        {
            return Err(format!(
                "tools.wasm '{}': sha256 must be 64 lowercase hexadecimal characters",
                self.id
            )
            .into());
        }
        if let Some(prefix) = self.prefix.as_deref()
            && !prefix.is_empty()
            && (prefix.len() >= MAX_TOOL_NAME_LEN
                || !prefix
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
        {
            return Err(format!("tools.wasm '{}': invalid prefix '{prefix}'", self.id).into());
        }
        if !(MIN_MEMORY_MIB..=MAX_MEMORY_MIB).contains(&self.max_memory_mib) {
            return Err(format!(
                "tools.wasm '{}': max_memory_mib must be between {MIN_MEMORY_MIB} and {MAX_MEMORY_MIB}",
                self.id
            )
            .into());
        }
        if !(MIN_TIMEOUT_MS..=MAX_TIMEOUT_MS).contains(&self.timeout_ms) {
            return Err(format!(
                "tools.wasm '{}': timeout_ms must be between {MIN_TIMEOUT_MS} and {MAX_TIMEOUT_MS}",
                self.id
            )
            .into());
        }
        if !(MIN_FUEL..=MAX_FUEL).contains(&self.fuel) {
            return Err(format!(
                "tools.wasm '{}': fuel must be between {MIN_FUEL} and {MAX_FUEL}",
                self.id
            )
            .into());
        }
        if !(MIN_CONCURRENCY..=MAX_CONCURRENCY).contains(&self.max_concurrency) {
            return Err(format!(
                "tools.wasm '{}': max_concurrency must be between {MIN_CONCURRENCY} and {MAX_CONCURRENCY}",
                self.id
            )
            .into());
        }
        Ok(())
    }
}

/// Resolved target for an exposed `wasmcp` tool.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct WasmToolTarget {
    pub(super) plugin_id: String,
    pub(super) exposed_name: String,
    pub(super) guest_name: String,
    pub(super) root_only: bool,
}

#[derive(Clone, Debug)]
struct ExposedWasmTool {
    target: WasmToolTarget,
    descriptor: Value,
}

/// Runtime registry of compiled, sandboxed `wasmcp` components.
#[derive(Clone, Default)]
pub(super) struct WasmRegistry {
    tools: Vec<ExposedWasmTool>,
    by_name: BTreeMap<String, usize>,
    #[cfg(not(target_os = "android"))]
    plugins: BTreeMap<String, Arc<runtime::LoadedPlugin>>,
}

impl std::fmt::Debug for WasmRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WasmRegistry")
            .field("tool_count", &self.tools.len())
            .finish()
    }
}

impl WasmRegistry {
    /// Load, verify, compile, and discover tools for all enabled `wasmcp` plugins.
    pub(super) fn load(configs: &[WasmPluginConfig]) -> Result<Self> {
        let mut seen_ids = HashSet::new();
        for cfg in configs {
            cfg.validate_fields()?;
            if !seen_ids.insert(cfg.id.as_str()) {
                return Err(format!("duplicate tools.wasm id '{}'", cfg.id).into());
            }
        }
        let enabled: Vec<&WasmPluginConfig> = configs.iter().filter(|cfg| cfg.enabled).collect();
        if enabled.is_empty() {
            return Ok(Self::default());
        }
        #[cfg(target_os = "android")]
        {
            let _ = enabled;
            return Err("wasmcp server plugins are not supported on Android targets".into());
        }
        #[cfg(not(target_os = "android"))]
        {
            runtime::load_plugins(&enabled)
        }
    }

    pub(super) fn resolve(&self, exposed_name: &str) -> Option<&WasmToolTarget> {
        self.by_name
            .get(exposed_name)
            .map(|&index| &self.tools[index].target)
    }

    pub(super) fn enabled_names(&self) -> Vec<&str> {
        self.tools
            .iter()
            .map(|entry| entry.target.exposed_name.as_str())
            .collect()
    }

    pub(super) fn descriptors(&self, root: bool) -> Vec<Value> {
        self.tools
            .iter()
            .filter(|entry| root || !entry.target.root_only)
            .map(|entry| entry.descriptor.clone())
            .collect()
    }

    /// Execute a resolved `wasmcp` tool inside an isolated Wasmtime sandbox on a blocking thread.
    pub(super) async fn call(
        &self,
        target: &WasmToolTarget,
        arguments: Value,
        session_id: Option<String>,
        protocol_version: String,
    ) -> Value {
        #[cfg(target_os = "android")]
        {
            let _ = (target, arguments, session_id, protocol_version);
            return super::hosts::tool_error("wasmcp server plugins are unsupported on Android");
        }
        #[cfg(not(target_os = "android"))]
        {
            let Some(plugin) = self.plugins.get(&target.plugin_id).cloned() else {
                return super::hosts::tool_error("wasmcp plugin is not loaded");
            };
            let Ok(_permit) = plugin.try_acquire_permit() else {
                return super::hosts::tool_error(&format!(
                    "wasmcp plugin '{}' busy: max_concurrency ({}) reached",
                    target.plugin_id,
                    plugin.max_concurrency()
                ));
            };
            let guest_name = target.guest_name.clone();
            let exposed_name = target.exposed_name.clone();
            match tokio::task::spawn_blocking(move || {
                let _permit = _permit;
                plugin.call_tool(&guest_name, arguments, session_id, &protocol_version)
            })
            .await
            {
                Ok(Ok(Some(result))) => result,
                Ok(Ok(None)) => super::hosts::tool_error(&format!(
                    "wasmcp plugin did not handle tool '{exposed_name}'"
                )),
                Ok(Err(error)) => super::hosts::tool_error(&error),
                Err(join_error) => {
                    super::hosts::tool_error(&format!("wasmcp execution failed: {join_error}"))
                }
            }
        }
    }
}

#[cfg_attr(target_os = "android", allow(dead_code))]
fn validate_exposed_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name.len() > MAX_TOOL_NAME_LEN
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(format!(
            "invalid wasmcp tool name '{name}': must be 1-{MAX_TOOL_NAME_LEN} ASCII alphanumeric, '_' or '-' characters"
        )
        .into());
    }
    Ok(())
}

/// Standardized inspection summary for a `wasmcp` WebAssembly component.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct WasmInspection {
    pub(crate) path: String,
    pub(crate) size_bytes: u64,
    pub(crate) sha256: String,
    pub(crate) wit_interface: &'static str,
    pub(crate) tools: Vec<Value>,
    pub(crate) config_snippet: String,
}

/// Validate a `wasmcp` component inside the default-deny sandbox and return its digest,
/// discovered MCP tool descriptors, and a ready-to-paste `[[tools.wasm]]` TOML snippet.
pub(crate) fn inspect_component(path: &Path) -> Result<WasmInspection> {
    #[cfg(target_os = "android")]
    {
        let _ = path;
        Err("wasmcp inspection is not supported on Android targets".into())
    }
    #[cfg(not(target_os = "android"))]
    {
        runtime::inspect_component(path)
    }
}

#[cfg(not(target_os = "android"))]
mod runtime {
    use std::{
        collections::BTreeMap,
        fs,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        thread,
        time::Duration,
    };

    use data_encoding::{BASE64, HEXLOWER};
    use ring::digest;
    use serde_json::{Map, Value, json};
    use wasmtime::{
        Config, Engine, Store, StoreLimits, StoreLimitsBuilder,
        component::{Component, Linker, ResourceTable},
    };
    use wasmtime_wasi::{
        WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView, p2::pipe::MemoryOutputPipe,
    };

    use std::collections::HashSet;
    use tokio::sync::{OwnedSemaphorePermit, Semaphore, TryAcquireError};

    use super::{
        DEFAULT_CONCURRENCY, DEFAULT_FUEL, DEFAULT_MEMORY_MIB, DEFAULT_TIMEOUT_MS, EPOCH_TICK_MS,
        ExposedWasmTool, MAX_COMPONENT_BYTES, MAX_OUTPUT_BYTES, MAX_TOOL_PAGES, WasmInspection,
        WasmPluginConfig, WasmRegistry, WasmToolTarget, validate_exposed_name,
    };
    use crate::Result;

    wasmtime::component::bindgen!({
        path: "wit/wasmcp",
        world: "tool-plugin",
        with: {
            "wasi:io": wasmtime_wasi::p2::bindings::sync::io,
        },
    });

    use wasmcp::mcp_v20251125::{
        mcp::{
            BlobData, CallToolRequest, CallToolResult, ContentBlock, ErrorCode, ListToolsRequest,
            ResourceContents, Session, TextData, Tool,
        },
        server_handler::MessageContext,
        server_io::MessageFrame,
    };

    const PIPE_LIMIT_BYTES: usize = 4096;
    const PROTOCOL_VERSION: &str = "2025-11-25";

    struct SandboxState {
        ctx: WasiCtx,
        table: ResourceTable,
        limits: StoreLimits,
    }

    impl WasiView for SandboxState {
        fn ctx(&mut self) -> WasiCtxView<'_> {
            WasiCtxView {
                ctx: &mut self.ctx,
                table: &mut self.table,
            }
        }
    }

    pub(super) struct LoadedPlugin {
        id: String,
        engine: Engine,
        instance_pre: ToolPluginPre<SandboxState>,
        max_memory_bytes: usize,
        epoch_ticks: u64,
        fuel: u64,
        max_concurrency: usize,
        semaphore: Arc<Semaphore>,
        ticker_stop: Arc<AtomicBool>,
    }

    impl Drop for LoadedPlugin {
        fn drop(&mut self) {
            self.ticker_stop.store(true, Ordering::Release);
        }
    }

    impl LoadedPlugin {
        fn compile(cfg: &WasmPluginConfig) -> Result<Self> {
            let meta = fs::metadata(&cfg.path).map_err(|error| {
                format!(
                    "tools.wasm '{}': cannot read {}: {error}",
                    cfg.id,
                    cfg.path.display()
                )
            })?;
            if !meta.is_file() {
                return Err(format!(
                    "tools.wasm '{}': {} is not a regular file",
                    cfg.id,
                    cfg.path.display()
                )
                .into());
            }
            if meta.len() > MAX_COMPONENT_BYTES {
                return Err(format!(
                    "tools.wasm '{}': component exceeds {MAX_COMPONENT_BYTES} byte limit",
                    cfg.id
                )
                .into());
            }
            let bytes = fs::read(&cfg.path).map_err(|error| {
                format!(
                    "tools.wasm '{}': cannot read {}: {error}",
                    cfg.id,
                    cfg.path.display()
                )
            })?;
            if let Some(expected) = cfg.sha256.as_deref() {
                let actual = HEXLOWER.encode(digest::digest(&digest::SHA256, &bytes).as_ref());
                if actual != expected {
                    return Err(format!(
                        "tools.wasm '{}': sha256 mismatch (expected {expected}, got {actual})",
                        cfg.id
                    )
                    .into());
                }
            }

            let mut engine_cfg = Config::new();
            engine_cfg.wasm_component_model(true);
            engine_cfg.consume_fuel(true);
            engine_cfg.epoch_interruption(true);
            let engine = Engine::new(&engine_cfg).map_err(|error| {
                format!(
                    "tools.wasm '{}': failed to initialize Wasmtime engine: {error}",
                    cfg.id
                )
            })?;
            let component = Component::from_binary(&engine, &bytes).map_err(|error| {
                format!(
                    "tools.wasm '{}': invalid WebAssembly component {}: {error}",
                    cfg.id,
                    cfg.path.display()
                )
            })?;
            let mut linker: Linker<SandboxState> = Linker::new(&engine);
            // Default-deny WASI Preview 2: no preopened dirs, no network, no host env/args.
            wasmtime_wasi::p2::add_to_linker_sync(&mut linker).map_err(|error| {
                format!(
                    "tools.wasm '{}': failed to link WASI Preview 2: {error}",
                    cfg.id
                )
            })?;
            let instance_pre = ToolPluginPre::new(linker.instantiate_pre(&component).map_err(
                |error| {
                    format!(
                        "tools.wasm '{}': component imports are not permitted by sandbox: {error}",
                        cfg.id
                    )
                },
            )?)
            .map_err(|error| {
                format!(
                    "tools.wasm '{}': component must export wasmcp:mcp-v20251125/tools@0.1.1: {error}",
                    cfg.id
                )
            })?;

            // Single shared epoch ticker per plugin engine avoids per-call thread spawning
            // and prevents a timed-out call from terminating unrelated concurrent calls.
            let ticker_stop = Arc::new(AtomicBool::new(false));
            let ticker_engine = engine.clone();
            let ticker_flag = ticker_stop.clone();
            thread::Builder::new()
                .name(format!("wasmcp-epoch-{}", cfg.id))
                .spawn(move || {
                    let interval = Duration::from_millis(EPOCH_TICK_MS);
                    while !ticker_flag.load(Ordering::Acquire) {
                        thread::sleep(interval);
                        if ticker_flag.load(Ordering::Acquire) {
                            break;
                        }
                        ticker_engine.increment_epoch();
                    }
                })
                .map_err(|error| {
                    format!(
                        "tools.wasm '{}': failed to start epoch ticker thread: {error}",
                        cfg.id
                    )
                })?;

            let epoch_ticks = cfg.timeout_ms.div_ceil(EPOCH_TICK_MS).max(1);
            Ok(Self {
                id: cfg.id.clone(),
                engine,
                instance_pre,
                max_memory_bytes: (cfg.max_memory_mib as usize) << 20,
                epoch_ticks,
                fuel: cfg.fuel,
                max_concurrency: cfg.max_concurrency,
                semaphore: Arc::new(Semaphore::new(cfg.max_concurrency)),
                ticker_stop,
            })
        }

        pub(super) fn try_acquire_permit(
            &self,
        ) -> std::result::Result<OwnedSemaphorePermit, TryAcquireError> {
            self.semaphore.clone().try_acquire_owned()
        }

        pub(super) fn max_concurrency(&self) -> usize {
            self.max_concurrency
        }

        fn new_store(&self) -> std::result::Result<Store<SandboxState>, String> {
            let limits = StoreLimitsBuilder::new()
                .memory_size(self.max_memory_bytes)
                .table_elements(10_000)
                .instances(16)
                .tables(16)
                .memories(4)
                .build();
            let ctx = WasiCtxBuilder::new()
                .stdout(MemoryOutputPipe::new(PIPE_LIMIT_BYTES))
                .stderr(MemoryOutputPipe::new(PIPE_LIMIT_BYTES))
                .build();
            let mut store = Store::new(
                &self.engine,
                SandboxState {
                    ctx,
                    table: ResourceTable::new(),
                    limits,
                },
            );
            store.limiter(|state| &mut state.limits);
            store
                .set_fuel(self.fuel)
                .map_err(|error| format!("failed to set Wasm fuel: {error}"))?;
            store.set_epoch_deadline(self.epoch_ticks);
            Ok(store)
        }

        fn message_context(protocol_version: &str, session_id: Option<String>) -> MessageContext {
            MessageContext {
                client_stream: None,
                protocol_version: protocol_version.to_owned(),
                session: session_id.map(|id| Session {
                    session_id: id,
                    store_id: String::new(),
                }),
                identity: None,
                frame: MessageFrame {
                    prefix: Vec::new(),
                    suffix: Vec::new(),
                },
                http_context: None,
            }
        }

        fn list_tools(&self) -> Result<Vec<Tool>> {
            let mut all_tools = Vec::new();
            let mut cursor: Option<String> = None;
            let mut seen_cursors = HashSet::new();
            for _page in 0..MAX_TOOL_PAGES {
                let mut store = self
                    .new_store()
                    .map_err(|msg| format!("tools.wasm '{}': {msg}", self.id))?;
                let instance = self.instance_pre.instantiate(&mut store).map_err(|error| {
                    format!("tools.wasm '{}': instantiate failed: {error}", self.id)
                })?;
                let ctx = Self::message_context(PROTOCOL_VERSION, None);
                let result = instance
                    .wasmcp_mcp_v20251125_tools()
                    .call_list_tools(
                        &mut store,
                        &ctx,
                        &ListToolsRequest {
                            cursor: cursor.clone(),
                        },
                    )
                    .map_err(|error| {
                        format!("tools.wasm '{}': list-tools trapped: {error}", self.id)
                    })?;
                let list = match result {
                    Ok(list) => list,
                    Err(code) => {
                        return Err(format!(
                            "tools.wasm '{}': list-tools returned error: {}",
                            self.id,
                            format_error_code(&code)
                        )
                        .into());
                    }
                };
                all_tools.extend(list.tools);
                match list.next_cursor {
                    Some(next) if !next.is_empty() => {
                        if !seen_cursors.insert(next.clone()) {
                            return Err(format!(
                                "tools.wasm '{}': list-tools returned duplicate pagination cursor",
                                self.id
                            )
                            .into());
                        }
                        cursor = Some(next);
                    }
                    _ => return Ok(all_tools),
                }
            }
            Err(format!(
                "tools.wasm '{}': list-tools exceeded {MAX_TOOL_PAGES} pagination pages",
                self.id
            )
            .into())
        }

        pub(super) fn call_tool(
            &self,
            guest_name: &str,
            arguments: Value,
            session_id: Option<String>,
            protocol_version: &str,
        ) -> std::result::Result<Option<Value>, String> {
            let mut store = self.new_store()?;
            let instance = self
                .instance_pre
                .instantiate(&mut store)
                .map_err(|error| format!("wasmcp instantiate failed: {error}"))?;
            let args_json = if arguments.is_null() {
                None
            } else {
                Some(arguments.to_string())
            };
            let ctx = Self::message_context(protocol_version, session_id);
            let request = CallToolRequest {
                name: guest_name.to_owned(),
                arguments: args_json,
            };
            let outcome = instance
                .wasmcp_mcp_v20251125_tools()
                .call_call_tool(&mut store, &ctx, &request)
                .map_err(|error| format_trap(&self.id, &error))?;
            match outcome {
                Ok(Some(reply)) => call_result_to_json(reply).map(Some),
                Ok(None) => Ok(None),
                Err(code) => Err(format!(
                    "wasmcp plugin '{}' error: {}",
                    self.id,
                    format_error_code(&code)
                )),
            }
        }
    }

    pub(super) fn inspect_component(path: &std::path::Path) -> Result<WasmInspection> {
        let meta = fs::metadata(path)
            .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        if !meta.is_file() {
            return Err(format!("{} is not a regular file", path.display()).into());
        }
        let bytes =
            fs::read(path).map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        let sha256 = HEXLOWER.encode(digest::digest(&digest::SHA256, &bytes).as_ref());
        let raw_stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("plugin");
        let suggested_id: String = raw_stem
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .take(64)
            .collect();
        let id = if suggested_id.is_empty() {
            "plugin".to_owned()
        } else {
            suggested_id
        };
        let cfg = WasmPluginConfig {
            id: id.clone(),
            path: path.to_path_buf(),
            enabled: true,
            root_only: false,
            sha256: Some(sha256.clone()),
            prefix: None,
            max_memory_mib: DEFAULT_MEMORY_MIB,
            timeout_ms: DEFAULT_TIMEOUT_MS,
            fuel: DEFAULT_FUEL,
            max_concurrency: DEFAULT_CONCURRENCY,
        };
        let loaded = LoadedPlugin::compile(&cfg)?;
        let discovered = loaded.list_tools()?;
        if discovered.is_empty() {
            return Err(format!("{}: component exported no MCP tools", path.display()).into());
        }
        let mut seen = HashSet::new();
        let mut tools = Vec::with_capacity(discovered.len());
        for tool in &discovered {
            validate_exposed_name(&tool.name)?;
            if !seen.insert(tool.name.as_str()) {
                return Err(
                    format!("{}: duplicate tool name '{}'", path.display(), tool.name).into(),
                );
            }
            tools.push(tool_to_descriptor(tool, &tool.name)?);
        }
        let path_str = path.display().to_string();
        let config_snippet = format!(
            "[[tools.wasm]]\nid = \"{id}\"\npath = \"{path_str}\"\nsha256 = \"{sha256}\"\nenabled = true\nroot_only = false\nmax_memory_mib = {DEFAULT_MEMORY_MIB}\ntimeout_ms = {DEFAULT_TIMEOUT_MS}\nfuel = {DEFAULT_FUEL}\nmax_concurrency = {DEFAULT_CONCURRENCY}\n"
        );
        Ok(WasmInspection {
            path: path_str,
            size_bytes: meta.len(),
            sha256,
            wit_interface: "wasmcp:mcp-v20251125/tools@0.1.1",
            tools,
            config_snippet,
        })
    }

    pub(super) fn load_plugins(configs: &[&WasmPluginConfig]) -> Result<WasmRegistry> {
        let mut plugins = BTreeMap::new();
        let mut tools = Vec::new();
        let mut by_name = BTreeMap::new();

        for cfg in configs {
            let loaded = Arc::new(LoadedPlugin::compile(cfg)?);
            let discovered = loaded.list_tools()?;
            if discovered.is_empty() {
                return Err(
                    format!("tools.wasm '{}': component exported no MCP tools", cfg.id).into(),
                );
            }
            let prefix = cfg.prefix.as_deref().unwrap_or("");
            for tool in discovered {
                let guest_name = tool.name.clone();
                let exposed_name = format!("{prefix}{guest_name}");
                validate_exposed_name(&exposed_name)?;
                if by_name.contains_key(&exposed_name) {
                    return Err(format!(
                        "duplicate wasmcp tool name '{exposed_name}' exported by plugin '{}'",
                        cfg.id
                    )
                    .into());
                }
                let descriptor = tool_to_descriptor(&tool, &exposed_name)?;
                let index = tools.len();
                tools.push(ExposedWasmTool {
                    target: WasmToolTarget {
                        plugin_id: cfg.id.clone(),
                        exposed_name: exposed_name.clone(),
                        guest_name,
                        root_only: cfg.root_only,
                    },
                    descriptor,
                });
                by_name.insert(exposed_name, index);
            }
            plugins.insert(cfg.id.clone(), loaded);
        }

        Ok(WasmRegistry {
            tools,
            by_name,
            plugins,
        })
    }

    fn tool_to_descriptor(tool: &Tool, exposed_name: &str) -> Result<Value> {
        let input_schema: Value = serde_json::from_str(&tool.input_schema).map_err(|error| {
            format!("wasmcp tool '{exposed_name}' has invalid input_schema JSON: {error}")
        })?;
        if !input_schema.is_object() {
            return Err(
                format!("wasmcp tool '{exposed_name}' input_schema must be a JSON object").into(),
            );
        }
        let mut obj = Map::new();
        obj.insert("name".into(), json!(exposed_name));
        obj.insert("inputSchema".into(), input_schema);
        if let Some(opts) = &tool.options {
            if let Some(title) = &opts.title {
                obj.insert("title".into(), json!(title));
            }
            if let Some(desc) = &opts.description {
                obj.insert("description".into(), json!(desc));
            }
            if let Some(output_schema) = &opts.output_schema {
                let parsed: Value = serde_json::from_str(output_schema).map_err(|error| {
                    format!("wasmcp tool '{exposed_name}' has invalid output_schema JSON: {error}")
                })?;
                if !parsed.is_object() {
                    return Err(format!(
                        "wasmcp tool '{exposed_name}' output_schema must be a JSON object"
                    )
                    .into());
                }
                obj.insert("outputSchema".into(), parsed);
            }
            if let Some(ann) = &opts.annotations {
                let mut ann_obj = Map::new();
                if let Some(t) = &ann.title {
                    ann_obj.insert("title".into(), json!(t));
                }
                if let Some(v) = ann.read_only_hint {
                    ann_obj.insert("readOnlyHint".into(), json!(v));
                }
                if let Some(v) = ann.destructive_hint {
                    ann_obj.insert("destructiveHint".into(), json!(v));
                }
                if let Some(v) = ann.idempotent_hint {
                    ann_obj.insert("idempotentHint".into(), json!(v));
                }
                if let Some(v) = ann.open_world_hint {
                    ann_obj.insert("openWorldHint".into(), json!(v));
                }
                if !ann_obj.is_empty() {
                    obj.insert("annotations".into(), Value::Object(ann_obj));
                }
            }
        }
        Ok(Value::Object(obj))
    }

    fn call_result_to_json(reply: CallToolResult) -> std::result::Result<Value, String> {
        let mut total_bytes = 0usize;
        let mut content = Vec::with_capacity(reply.content.len());
        for block in reply.content {
            let item = match block {
                ContentBlock::Text(text) => {
                    let body = match text.text {
                        TextData::Text(s) => s,
                        TextData::TextStream(_) => {
                            return Err("streaming text content is not supported yet".into());
                        }
                    };
                    total_bytes = total_bytes.saturating_add(body.len());
                    json!({ "type": "text", "text": body })
                }
                ContentBlock::Image(blob) => {
                    let bytes = match blob.data {
                        BlobData::Blob(b) => b,
                        BlobData::BlobStream(_) => {
                            return Err("streaming binary content is not supported yet".into());
                        }
                    };
                    total_bytes = total_bytes.saturating_add(bytes.len());
                    json!({
                        "type": "image",
                        "data": BASE64.encode(&bytes),
                        "mimeType": blob.mime_type,
                    })
                }
                ContentBlock::Audio(blob) => {
                    let bytes = match blob.data {
                        BlobData::Blob(b) => b,
                        BlobData::BlobStream(_) => {
                            return Err("streaming binary content is not supported yet".into());
                        }
                    };
                    total_bytes = total_bytes.saturating_add(bytes.len());
                    json!({
                        "type": "audio",
                        "data": BASE64.encode(&bytes),
                        "mimeType": blob.mime_type,
                    })
                }
                ContentBlock::ResourceLink(link) => {
                    let mut entry = Map::new();
                    entry.insert("type".into(), json!("resource_link"));
                    entry.insert("uri".into(), json!(link.uri));
                    entry.insert("name".into(), json!(link.name));
                    if let Some(opts) = link.options {
                        if let Some(t) = opts.title {
                            entry.insert("title".into(), json!(t));
                        }
                        if let Some(d) = opts.description {
                            entry.insert("description".into(), json!(d));
                        }
                        if let Some(m) = opts.mime_type {
                            entry.insert("mimeType".into(), json!(m));
                        }
                    }
                    Value::Object(entry)
                }
                ContentBlock::EmbeddedResource(embedded) => match embedded.resource {
                    ResourceContents::Text(res) => {
                        let body = match res.text {
                            TextData::Text(s) => s,
                            TextData::TextStream(_) => {
                                return Err(
                                    "streaming resource content is not supported yet".into()
                                );
                            }
                        };
                        total_bytes = total_bytes.saturating_add(body.len());
                        let mut inner = Map::new();
                        inner.insert("uri".into(), json!(res.uri));
                        inner.insert("text".into(), json!(body));
                        if let Some(mime) = res.options.and_then(|o| o.mime_type) {
                            inner.insert("mimeType".into(), json!(mime));
                        }
                        json!({ "type": "resource", "resource": Value::Object(inner) })
                    }
                    ResourceContents::Blob(res) => {
                        let bytes = match res.blob {
                            BlobData::Blob(b) => b,
                            BlobData::BlobStream(_) => {
                                return Err(
                                    "streaming resource content is not supported yet".into()
                                );
                            }
                        };
                        total_bytes = total_bytes.saturating_add(bytes.len());
                        let mut inner = Map::new();
                        inner.insert("uri".into(), json!(res.uri));
                        inner.insert("blob".into(), json!(BASE64.encode(&bytes)));
                        if let Some(mime) = res.options.and_then(|o| o.mime_type) {
                            inner.insert("mimeType".into(), json!(mime));
                        }
                        json!({ "type": "resource", "resource": Value::Object(inner) })
                    }
                },
            };
            if total_bytes > MAX_OUTPUT_BYTES {
                return Err(format!(
                    "wasmcp tool output exceeded {MAX_OUTPUT_BYTES} byte limit"
                ));
            }
            content.push(item);
        }

        let mut obj = Map::new();
        obj.insert("content".into(), Value::Array(content));
        if let Some(is_error) = reply.is_error {
            obj.insert("isError".into(), json!(is_error));
        }
        if let Some(raw_structured) = reply.structured_content {
            if raw_structured.len() > MAX_OUTPUT_BYTES {
                return Err(format!(
                    "wasmcp structuredContent exceeded {MAX_OUTPUT_BYTES} byte limit"
                ));
            }
            let parsed: Value = serde_json::from_str(&raw_structured).map_err(|error| {
                format!("wasmcp returned invalid structuredContent JSON: {error}")
            })?;
            obj.insert("structuredContent".into(), parsed);
        }
        Ok(Value::Object(obj))
    }

    fn format_error_code(code: &ErrorCode) -> String {
        let err = match code {
            ErrorCode::ParseError(e)
            | ErrorCode::InvalidRequest(e)
            | ErrorCode::MethodNotFound(e)
            | ErrorCode::InvalidParams(e)
            | ErrorCode::InternalError(e)
            | ErrorCode::Server(e)
            | ErrorCode::JsonRpc(e)
            | ErrorCode::Mcp(e) => e,
        };
        format!("{} ({})", err.message, err.code)
    }

    fn format_trap(plugin_id: &str, error: &wasmtime::Error) -> String {
        let msg = error.to_string();
        if msg.contains("all fuel consumed") {
            format!("wasmcp plugin '{plugin_id}' exceeded CPU fuel limit")
        } else if msg.contains("epoch deadline") {
            format!("wasmcp plugin '{plugin_id}' exceeded execution timeout")
        } else {
            format!("wasmcp plugin '{plugin_id}' trapped: {msg}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tunnel::server::tools::{ToolRegistry, ToolsConfig};
    use data_encoding::HEXLOWER;
    use ring::digest;
    use serde_json::json;

    #[test]
    fn config_validation_rejects_bad_fields_and_duplicates() {
        let bad_id: ToolsConfig = toml::from_str(
            r#"
[[wasm]]
id = "bad id"
path = "plugin.wasm"
"#,
        )
        .unwrap();
        assert!(bad_id.validate().is_err());

        let bad_sha: ToolsConfig = toml::from_str(
            r#"
[[wasm]]
id = "calc"
path = "plugin.wasm"
sha256 = "not-a-sha"
"#,
        )
        .unwrap();
        assert!(bad_sha.validate().is_err());

        let bad_mem: ToolsConfig = toml::from_str(
            r#"
[[wasm]]
id = "calc"
path = "plugin.wasm"
max_memory_mib = 0
"#,
        )
        .unwrap();
        assert!(bad_mem.validate().is_err());

        let dup_id: ToolsConfig = toml::from_str(
            r#"
[[wasm]]
id = "dup"
path = "a.wasm"
enabled = false

[[wasm]]
id = "dup"
path = "b.wasm"
enabled = false
"#,
        )
        .unwrap();
        assert!(dup_id.validate().is_err());

        let bad_conc: ToolsConfig = toml::from_str(
            r#"
[[wasm]]
id = "calc"
path = "plugin.wasm"
max_concurrency = 0
"#,
        )
        .unwrap();
        assert!(bad_conc.validate().is_err());

        let disabled_missing: ToolsConfig = toml::from_str(
            r#"
[[wasm]]
id = "off"
path = "does-not-exist.wasm"
enabled = false
"#,
        )
        .unwrap();
        assert!(disabled_missing.validate().is_ok());
    }

    #[cfg(not(target_os = "android"))]
    #[tokio::test]
    async fn loads_and_executes_reference_wasmcp_component_in_sandbox() {
        let wasm_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("examples/wasmcp-plugin/target/wasm32-wasip2/release/ssmcp_wasmcp_example.wasm");
        if !wasm_path.is_file() {
            // Reference guest component is built separately with wasm32-wasip2.
            return;
        }
        let bytes = std::fs::read(&wasm_path).expect("read reference wasm");
        let sha256 = HEXLOWER.encode(digest::digest(&digest::SHA256, &bytes).as_ref());

        // Inspect component directly without receiver.toml.
        let inspected = inspect_component(&wasm_path).expect("inspect reference wasm");
        assert_eq!(inspected.sha256, sha256);
        assert_eq!(inspected.wit_interface, "wasmcp:mcp-v20251125/tools@0.1.1");
        assert_eq!(inspected.tools.len(), 2);
        assert!(inspected.config_snippet.contains(&sha256));

        // Reject wrong SHA-256 pin before compilation.
        let wrong_sha = WasmPluginConfig {
            id: "example".into(),
            path: wasm_path.clone(),
            enabled: true,
            root_only: false,
            sha256: Some("0".repeat(64)),
            prefix: None,
            max_memory_mib: 16,
            timeout_ms: 2_000,
            fuel: 10_000_000,
            max_concurrency: DEFAULT_CONCURRENCY,
        };
        assert!(WasmRegistry::load(&[wrong_sha]).is_err());

        // Load with verified SHA-256 and optional prefix.
        let cfg = ToolsConfig {
            wasm: vec![
                WasmPluginConfig {
                    id: "example".into(),
                    path: wasm_path.clone(),
                    enabled: true,
                    root_only: false,
                    sha256: Some(sha256.clone()),
                    prefix: Some("meta_".into()),
                    max_memory_mib: 16,
                    timeout_ms: 2_000,
                    fuel: 10_000_000,
                    max_concurrency: DEFAULT_CONCURRENCY,
                },
                WasmPluginConfig {
                    id: "root_only_example".into(),
                    path: wasm_path.clone(),
                    enabled: true,
                    root_only: true,
                    sha256: Some(sha256.clone()),
                    prefix: Some("root_".into()),
                    max_memory_mib: 16,
                    timeout_ms: 2_000,
                    fuel: 10_000_000,
                    max_concurrency: DEFAULT_CONCURRENCY,
                },
            ],
            ..ToolsConfig::default()
        };
        let registry = ToolRegistry::from_config(&cfg).expect("load wasmcp plugins");
        let root_list = registry.list(true, None);
        let root_names: Vec<&str> = root_list["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(root_names.contains(&"meta_calc"));
        assert!(root_names.contains(&"meta_json_extract"));
        assert!(root_names.contains(&"root_calc"));

        let scoped_list = registry.list(false, None);
        let scoped_names: Vec<&str> = scoped_list["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(scoped_names.contains(&"meta_calc"));
        assert!(!scoped_names.contains(&"root_calc"));

        // Execute calc inside sandbox.
        let calc_target = registry.resolve_wasm("meta_calc").expect("meta_calc");
        let reply = registry
            .call_wasm(
                &calc_target,
                json!({"op": "mul", "a": 6, "b": 7}),
                Some("sess-1".into()),
                "2025-11-25".into(),
            )
            .await;
        assert_eq!(reply["isError"], false);
        assert_eq!(reply["content"][0]["text"], "42");
        assert_eq!(reply["structuredContent"]["result"], 42.0);

        // Execute json_extract inside sandbox.
        let json_target = registry
            .resolve_wasm("meta_json_extract")
            .expect("meta_json_extract");
        let extracted = registry
            .call_wasm(
                &json_target,
                json!({"input": r#"{"user":{"name":"ssmcp"}}"#, "pointer": "/user/name"}),
                None,
                "2025-11-25".into(),
            )
            .await;
        assert_eq!(extracted["isError"], false);
        assert_eq!(extracted["structuredContent"]["value"], "ssmcp");

        // Enforce CPU fuel limit cleanly without crashing host.
        let low_fuel_cfg = ToolsConfig {
            wasm: vec![WasmPluginConfig {
                id: "low_fuel".into(),
                path: wasm_path,
                enabled: true,
                root_only: false,
                sha256: Some(sha256),
                prefix: Some("tiny_".into()),
                max_memory_mib: 16,
                timeout_ms: 2_000,
                fuel: MIN_FUEL,
                max_concurrency: 1,
            }],
            ..ToolsConfig::default()
        };
        if let Ok(low_reg) = ToolRegistry::from_config(&low_fuel_cfg)
            && let Some(target) = low_reg.resolve_wasm("tiny_json_extract")
        {
            let big = format!(
                "{{\"items\":[{}]}}",
                "1,".repeat(5000).trim_end_matches(',')
            );
            let err = low_reg
                .call_wasm(
                    &target,
                    json!({"input": big, "pointer": "/items/0"}),
                    None,
                    "2025-11-25".into(),
                )
                .await;
            assert_eq!(err["isError"], true);
            assert!(
                err["content"][0]["text"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("fuel")
            );
        }
    }
}
