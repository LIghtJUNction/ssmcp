.pragma library

function backend(scope, args) {
  var unit = scope === "system" ? "ssmcp.service" : "ssmcp.service"
  var flag = scope === "system" ? "--system" : "--user"
  var cmd = [
    "sh",
    "-c",
    'bin=$(systemctl ' + flag + ' show -p ExecStart --value ' + unit + ' 2>/dev/null | sed -n "s/.*path=\\([^ ;]*\\).*/\\1/p"); ' +
    'if [ -z "$bin" ] || [ ! -x "$bin" ]; then bin=$(command -v ssmcp || echo /usr/bin/ssmcp); fi; ' +
    'exec "$bin" "$@"',
    "ssmcp-omarchy"
  ]
  for (var i = 0; i < args.length; i++) cmd.push(String(args[i]))
  return cmd
}

function config(scope, action) {
  var args = ["config", "--json", action]
  if (scope === "system") args.push("--system")
  return backend(scope, args)
}
