import QtQuick
import Quickshell.Io

QtObject {
  id: root

  required property string scope
  property string loadState: ""
  property string activeState: ""
  property string unitFileState: ""
  property bool customUnit: false
  property string error: ""
  readonly property bool running: ["active", "activating", "reloading", "deactivating", "refreshing"].includes(activeState)
  readonly property bool busy: action.running
  readonly property var command: ["/usr/bin/systemctl", "--" + scope, "--no-pager"]

  function refresh() {
    if (!action.running && !status.running) status.running = true
  }

  function change(verb) {
    if (busy) return
    error = ""
    action.command = command.concat([verb, "ssmcp.service"])
    action.running = true
  }

  property Process status: Process {
    command: root.command.concat(["show", "-p", "LoadState", "-p", "ActiveState",
      "-p", "UnitFileState", "-p", "FragmentPath", "ssmcp.service"])
    stdout: StdioCollector { id: details }
    onExited: function(code) {
      const fields = {}
      for (const line of details.text.split("\n")) {
        const separator = line.indexOf("=")
        if (separator >= 0) fields[line.slice(0, separator)] = line.slice(separator + 1)
      }
      root.loadState = fields.LoadState || ""
      root.activeState = fields.ActiveState || ""
      root.unitFileState = fields.UnitFileState || ""
      const path = fields.FragmentPath || ""
      root.customUnit = path !== "" && !/^\/(usr\/(local\/)?lib|lib)\/systemd\/(system|user)\/ssmcp\.service$/.test(path)
    }
  }

  property Process action: Process {
    stderr: StdioCollector { id: diagnostics }
    onExited: function(code) {
      if (code !== 0) root.error = diagnostics.text.trim() || String(code)
      // running is cleared after onExited.
      Qt.callLater(root.refresh)
    }
  }
}
