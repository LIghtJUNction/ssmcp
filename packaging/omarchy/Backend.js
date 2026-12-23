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

function plugin(scope, action, id, preview, reviewed) {
  // Only validated IDs and separately encoded argv are passed to the CLI.
  const commands = ["list", "search", "inspect", "config", "install", "enable", "disable", "update", "remove", "configure"]
  if (!commands.includes(action)) throw new Error("Invalid plugin action")
  const args = ["plugin", action]
  if (!["list", "search"].includes(action)) {
    if (typeof id !== "string" || !/^[a-z](?:[a-z0-9-]{0,62}[a-z0-9])?$/.test(id))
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
  return backend(scope, args.concat(["--json"]))
}

function pluginRows(installed, registry) {
  const rows = new Map(registry.map(item => [item.id, Object.assign({}, item, {installed: false, available: true})]))
  for (const item of installed) {
    const present = rows.get(item.id)
    rows.set(item.id, Object.assign({}, item, {
      installed: true, available: !!present, registryVersion: present ? present.version : ""
    }))
  }
  return Array.from(rows.values()).sort((a, b) => a.id.localeCompare(b.id))
}
