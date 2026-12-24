// Real PluginManager, isolated offscreen shell and temporary publisher config.
import QtQuick
import Quickshell
import qs.Commons as Commons
import "plugin" as Plugin

ShellRoot {
  Window {
    id: win
    visible: true
    width: 780
    height: 620
    color: Commons.Color.background
    Plugin.PluginManager { id: manager; anchors.fill: parent; anchors.margins: 18 }
    property int step: 0
    property string oldFingerprint: ""
    function require(ok, description) {
      if (ok) return true
      console.error("FAIL plugin manager fixture:", description)
      Qt.exit(1)
      return false
    }
    Component.onCompleted: manager.openFor("user", false)
    Timer {
      interval: 120
      running: true
      repeat: true
      onTriggered: {
        if (manager.operation) return
        if (win.step === 0) {
          if (!manager.loaded) return
          if (!win.require(manager.runtime && !manager.runtime.supported && manager.runtime.platform === "linux", "separate actual runtime capability")) return
          if (!win.require(manager.installed.length === 0 && manager.registry.some(p => p.id === "p2mcp"), "actual inventory")) return
          manager.choose("p2mcp")
          win.step = 1
        } else if (win.step === 1) {
          if (!manager.manifest || !manager.configuration) return
          if (!win.require(manager.configuration.source === "registry", "registry read-only typed schema")) return
          manager.prepare("install")
          win.step = 2
        } else if (win.step === 2) {
          if (!manager.manifest) return
          if (!win.require(manager.pending === "install" && manager.showManifest, "explicit install review")) return
          manager.cancelPending()
          win.step = 3
        } else if (win.step === 3) {
          if (!manager.configuration || !manager.manifest) return
          if (!win.require(manager.installed.length === 0 && manager.configuration.source === "registry", "cancel performed no install")) return
          manager.prepare("install")
          win.step = 4
        } else if (win.step === 4) {
          if (!manager.manifest) return
          manager.confirmPending()
          win.step = 5
        } else if (win.step === 5) {
          if (!manager.loaded || !manager.configuration || !manager.manifest) return
          if (!win.require(manager.chosen.installed && !manager.chosen.enabled, "installed disabled after explicit review")) return
          const f = manager.configuration.fields[0]
          if (!win.require(f.key === "port" && f.value === 7330, "real typed field")) return
          manager.prepareSetting(f, 7399)
          if (!win.require(manager.pending === "configure" && manager.settingReview.value === 7399, "setting draft")) return
          manager.cancelPending()
          win.step = 6
        } else if (win.step === 6) {
          if (!manager.configuration || !manager.manifest) return
          if (!win.require(manager.configuration.fields[0].value === 7330, "cancel setting no write")) return
          win.oldFingerprint = manager.manifest.fingerprint
          manager.prepareSetting(manager.configuration.fields[0], 7399)
          manager.confirmPending()
          win.step = 7
        } else if (win.step === 7) {
          if (!manager.loaded || !manager.configuration || !manager.manifest) return
          if (!win.require(manager.configuration.fields[0].value === 7399 && manager.manifest.fingerprint !== win.oldFingerprint, "CAS setting saved, new fingerprint")) return
          manager.prepare("enable")
          win.step = 8
        } else if (win.step === 8) {
          if (!manager.manifest) return
          manager.manifest = Object.assign({}, manager.manifest, {fingerprint:win.oldFingerprint})
          manager.confirmPending()
          win.step = 9
        } else if (win.step === 9) {
          if (!win.require(!manager.loaded && manager.pending === "" && !manager.manifest && manager.message !== "", "stale review rejected; no retry")) return
          manager.refresh()
          win.step = 10
        } else if (win.step === 10) {
          if (!manager.loaded || !manager.configuration || !manager.manifest) return
          if (!win.require(!manager.chosen.enabled && manager.configuration.fields[0].value === 7399, "failed stale enable preserved disabled configuration")) return
          manager.prepare("enable")
          win.step = 11
        } else if (win.step === 11) {
          if (!manager.manifest) return
          manager.confirmPending()
          win.step = 12
        } else if (win.step === 12) {
          if (!manager.loaded || !manager.configuration) return
          if (!win.require(manager.chosen.enabled && manager.configuration.fields[0].value === 7399, "fresh explicitly reviewed retry succeeds")) return
          console.log("PASS plugin manager fixture")
          Qt.quit()
        }
      }
    }
  }
}
