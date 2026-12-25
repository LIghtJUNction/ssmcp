.pragma library

function backend(scope, args) {
  // System edits must use the administrator-owned backend through Polkit.
  if (scope === "system")
    return ["/usr/bin/pkexec", "/usr/bin/ssmcp"].concat(args, ["--system"])

  // A user install may be newer than the system package even when the shell's
  // inherited PATH lists /usr/bin first. Preserve stdin and separate arguments.
  return ["/bin/sh", "-c",
    'if [ -x "$HOME/.local/bin/ssmcp" ]; then\n'
      + '  exec "$HOME/.local/bin/ssmcp" "$@"\n'
      + 'fi\n'
      + 'exec ssmcp "$@"',
    "ssmcp"].concat(args)
}

function config(scope, action) {
  return backend(scope, ["config", action])
}

function validPluginId(id) {
  return typeof id === "string" && /^[a-z](?:[a-z0-9-]{0,62}[a-z0-9])?$/.test(id)
}

function validAbsolutePath(path) {
  return typeof path === "string" && path.startsWith("/") && path.length > 1 && path.length < 4096 && !path.includes("\0")
}

function plugin(scope, action, id, preview, reviewed) {
  // Only validated IDs and separately encoded argv are passed to the CLI.
  const commands = ["list", "search", "inspect", "config", "install", "enable", "disable", "update", "remove", "configure", "runtimes", "inspect_file", "install_file", "update_file"]
  if (!commands.includes(action)) throw new Error("Invalid plugin action")
  if (action === "inspect_file") {
    if (!validAbsolutePath(id)) throw new Error("Invalid manifest file path")
    return backend(scope, ["plugin", "inspect", "--fingerprint", "--json", "--", id])
  }
  if (action === "install_file") {
    if (!validAbsolutePath(preview)) throw new Error("Invalid manifest file path")
    return backend(scope, ["plugin", "install", "--json", "--", preview])
  }
  if (action === "update_file") {
    if (!validPluginId(id) || !validAbsolutePath(preview)) throw new Error("Invalid plugin update target")
    return backend(scope, ["plugin", "update", "--yes", "--json", "--", id, preview])
  }
  const args = ["plugin", action]
  if (!["list", "search", "runtimes"].includes(action)) {
    if (!validPluginId(id))
      throw new Error("Invalid plugin ID")
    args.push(id)
  }
  if (preview === "update" && action === "inspect") args.push("--update")
  else if (preview === true && ["inspect","config"].includes(action)) args.push("--registry")
  if (action === "inspect") args.push("--fingerprint")
  if (["install","enable","update"].includes(action)) {
    if (!reviewed || reviewed.id !== id || typeof reviewed.config !== "string" || reviewed.schema_version !== 1
        || !/^[a-f0-9]{64}$/.test(reviewed.fingerprint))
      throw new Error("A reviewed manifest fingerprint is required")
    args[1] = action === "enable" ? "enable-exact" : action + "-reviewed"
    args.push(reviewed.fingerprint)
    if (action !== "install") args.push("--yes")
  }
  if (action === "configure") {
    if (!reviewed || typeof reviewed.key !== "string" || !/^[a-z][a-z0-9_-]{0,63}$/.test(reviewed.key)
        || !Number.isSafeInteger(reviewed.old) || !Number.isSafeInteger(reviewed.value))
      throw new Error("Invalid typed plugin setting")
    args.push(reviewed.key, String(reviewed.old), String(reviewed.value))
  }
  // Runtime capability discovery reads no config and never needs elevation.
  if (action === "runtimes" && scope === "system")
    return ["/usr/bin/ssmcp"].concat(args, ["--json", "--system"])
  return backend(scope, args.concat(["--json"]))
}

function pluginList(items, installed) {
  if (!Array.isArray(items) || items.length > 512) throw new Error("Invalid plugin list")
  const ids = new Set()
  return items.map(item => {
    if (!item || !validPluginId(item.id) || ids.has(item.id)
        || typeof item.version !== "string" || !/^[A-Za-z0-9.+-]{1,64}$/.test(item.version)
        || (installed && typeof item.enabled !== "boolean"))
      throw new Error("Invalid plugin list item")
    ids.add(item.id)
    return {id:item.id, version:item.version,
      name:typeof item.name === "string" ? item.name.slice(0,128) : item.id,
      description:typeof item.description === "string" ? item.description.slice(0,4096) : "",
      enabled:installed ? item.enabled : false}
  })
}

function reviewedManifest(result, id) {
  const m = result && result.manifest
  const expectedId = id || (m && m.id)
  if (!m || m.id !== expectedId || !validPluginId(expectedId) || m.schema_version !== 1
      || typeof m.version !== "string" || !/^[A-Za-z0-9.+-]{1,64}$/.test(m.version)
      || typeof m.name !== "string" || m.name.length > 128
      || typeof m.description !== "string" || m.description.length > 4096
      || typeof m.homepage !== "string" || m.homepage.length > 2048
      || typeof m.config !== "string" || m.config.length > 1024*1024
      || !/^[a-f0-9]{64}$/.test(result.fingerprint))
    throw new Error("Unexpected reviewed manifest")
  return {schema_version:m.schema_version,id:m.id,version:m.version,name:m.name,
    description:m.description,homepage:m.homepage,config:m.config,fingerprint:result.fingerprint}
}

function pluginConfiguration(result, id) {
  if (!result || result.id !== id || result.schema_version !== 1
      || !["registry", "installed"].includes(result.source)
      || !Array.isArray(result.fields) || result.fields.length > 64
      || typeof result.reviewed_registry_variant !== "boolean"
      || !result.capabilities || !Array.isArray(result.capabilities.transport)
      || result.capabilities.transport.length > 8)
    throw new Error("Unexpected settings schema")
  for (const f of result.fields) {
    if (!f || typeof f.key !== "string" || !/^[a-z][a-z0-9_-]{0,63}$/.test(f.key)
        || f.type !== "integer" || !Number.isSafeInteger(f.value)
        || !Number.isSafeInteger(f.minimum) || !Number.isSafeInteger(f.maximum)
        || f.minimum > f.value || f.maximum < f.value
        || typeof f.mutable_when_disabled !== "boolean")
      throw new Error("Unsupported typed plugin field")
  }
  return result
}

function runtimeAvailability(result) {
  if (!result || typeof result.supported !== "boolean" || typeof result.platform !== "string"
      || !/^[A-Za-z0-9_-]{1,32}$/.test(result.platform)
      || !Array.isArray(result.runtimes) || result.runtimes.length > 64)
    throw new Error("Invalid runtime capability response")
  return {supported:result.supported, platform:result.platform, count:result.runtimes.length}
}

function pluginRows(installed, registry) {
  const rows = new Map(pluginList(registry, false).map(item => [item.id, Object.assign({}, item, {installed: false, available: true, registryVersion: item.version, hasUpdate: false})]))
  for (const item of pluginList(installed, true)) {
    const present = rows.get(item.id)
    const regVer = present ? present.version : ""
    rows.set(item.id, Object.assign({}, item, {
      installed: true, available: !!present, registryVersion: regVer,
      hasUpdate: Boolean(regVer && regVer !== item.version)
    }))
  }
  return Array.from(rows.values()).sort((a, b) => Number(b.installed) - Number(a.installed) || a.id.localeCompare(b.id))
}
