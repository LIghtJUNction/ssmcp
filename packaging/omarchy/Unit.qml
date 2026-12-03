import QtQuick
import Quickshell.Io

QtObject {
  id: root

  required property string scope
  property var units: ({})
  property string selection: ""
  property string error: ""
  property bool restarted: false
  property string checkingStop: ""
  readonly property string defaultUnit: "ssmcp.service"
  readonly property string name: selection || Object.keys(units).find(unit => isRunning(units[unit])) || defaultUnit
  readonly property var options: Array.from(new Set([defaultUnit, ...Object.keys(units), name])).sort()
  readonly property var selected: units[name] || {}
  readonly property string loadState: selected.LoadState || ""
  readonly property string activeState: selected.ActiveState || ""
  readonly property bool customUnit: Boolean(selected.FragmentPath)
    && !/^\/(usr\/(local\/)?lib|lib)\/systemd\/(system|user)\/ssmcp(?:@)?\.service$/.test(selected.FragmentPath)
  readonly property bool running: isRunning(selected)
  readonly property bool anyRunning: Object.values(units).some(isRunning)
  readonly property bool busy: action.running || targetProcess.running || checkingStop !== ""
  readonly property var command: ["/usr/bin/systemctl", "--" + scope, "--no-pager"]

  function isRunning(unit) {
    return ["active", "activating", "reloading", "deactivating", "refreshing"].includes(unit.ActiveState)
  }

  function select(unit) {
    selection = unit
    error = ""
    restarted = false
    refresh()
  }

  function selectTarget(target) {
    if (!target.trim() || busy) return
    error = ""
    targetProcess.command = ["/usr/bin/systemd-escape", "--template=ssmcp@.service", "--", target.trim()]
    targetProcess.running = true
  }

  function refresh() {
    if (!action.running && !status.running) status.running = true
  }

  function change(verb) {
    if (busy) return
    error = ""
    restarted = false
    action.unit = name
    action.verb = verb
    selection = name
    // Disable an enabled unit when stopping so login or a target activation
    // cannot bring it back. Still stop static or manually started units.
    const enabled = ["enabled", "enabled-runtime"].includes(selected.UnitFileState)
    let args = [verb]
    if (verb === "stop" && enabled)
      args = ["disable", "--now"].concat(selected.UnitFileState === "enabled-runtime" ? ["--runtime"] : [])
    if (verb === "start" && selected.UnitFileState === "disabled")
      args = ["enable", "--now"]
    action.command = command.concat(args, [name])
    action.running = true
  }

  property Process targetProcess: Process {
    stdout: StdioCollector { id: escaped }
    stderr: StdioCollector { id: escapeError }
    onExited: function(code) {
      if (code === 0) root.select(escaped.text.trim())
      else root.error = escapeError.text.trim() || String(code)
    }
  }

  property Process status: Process {
    command: root.command.concat(["show", "--property=Id,LoadState,ActiveState,UnitFileState,FragmentPath",
      root.defaultUnit, root.name, "ssmcp@*.service"])
    stdout: StdioCollector { id: details }
    onExited: {
      const units = {}
      for (const block of details.text.trim().split(/\n\n+/)) {
        const fields = {}
        for (const line of block.split("\n")) {
          const separator = line.indexOf("=")
          if (separator >= 0) fields[line.slice(0, separator)] = line.slice(separator + 1)
        }
        if (fields.Id && fields.Id !== "ssmcp@.service") units[fields.Id] = fields
      }
      root.units = units
      if (verify.ready) {
        const unit = units[root.checkingStop]
        root.restarted = Boolean(unit) && root.isRunning(unit)
        root.checkingStop = ""
        verify.ready = false
      }
    }
  }

  property Process action: Process {
    property string unit: ""
    property string verb: ""
    stderr: StdioCollector { id: diagnostics }
    onExited: function(code) {
      if (code !== 0) {
        root.error = diagnostics.text.trim() || String(code)
      } else if (verb === "stop") {
        root.checkingStop = unit
        verify.restart()
      }
      Qt.callLater(root.refresh)
    }
  }

  property Timer verify: Timer {
    property bool ready: false
    interval: 3000
    onTriggered: {
      ready = true
      root.refresh()
    }
  }
}
