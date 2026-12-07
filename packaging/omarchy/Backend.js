.pragma library

function config(scope, action) {
  // System edits must use the administrator-owned backend through Polkit.
  if (scope === "system")
    return ["/usr/bin/pkexec", "/usr/bin/ssmcp", "config", action, "--system"]

  // A user install may be newer than the system package even when the shell's
  // inherited PATH lists /usr/bin first. Preserve stdin and separate arguments.
  return ["/bin/sh", "-c",
    'if [ -x "$HOME/.local/bin/ssmcp" ]; then\n'
      + '  exec "$HOME/.local/bin/ssmcp" "$@"\n'
      + 'fi\n'
      + 'exec ssmcp "$@"',
    "ssmcp", "config", action]
}
