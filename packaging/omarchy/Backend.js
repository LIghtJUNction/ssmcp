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

function plugin(scope, action, id, registry) {
  // Only one manifest ID from validated JSON is ever accepted as an argument.
  const commands = ["list", "search", "inspect", "install", "enable", "disable", "update", "remove"]
  if (!commands.includes(action)) throw new Error("Invalid plugin action")
  const args = ["plugin", action]
  if (!["list", "search"].includes(action)) {
    if (typeof id !== "string" || !/^[a-z](?:[a-z0-9-]{0,62}[a-z0-9])?$/.test(id))
      throw new Error("Invalid plugin ID")
    args.push(id)
  }
  if (registry && action === "inspect") args.push("--registry")
  if (action === "enable" || action === "update") args.push("--yes")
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
