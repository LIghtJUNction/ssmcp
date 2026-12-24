import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import Quickshell.Io
import qs.Commons as Commons
import qs.Ui as Ui
import "Backend.js" as Backend

FocusScope {
  id: root

  signal backRequested()
  property string scope: "user"
  property bool customUnit: false
  property var installed: []
  property var registry: []
  property string selected: ""
  property var manifest: null
  property var configuration: null
  property var runtime: null
  property var settingReview: null
  property bool showManifest: false
  property bool refreshRuntime: true
  property string operation: ""
  property string pending: ""
  property string message: ""
  property string diagnostic: ""
  property bool loaded: false
  readonly property Item focusItem: query
  readonly property var rows: Backend.pluginRows(installed, registry)
  readonly property var chosen: rows.find(row => row.id === selected)
  readonly property var filtered: rows.filter(row => [row.id,row.name,row.description]
    .join(" ").toLowerCase().includes(query.text.trim().toLowerCase()))

  function openFor(newScope, customized) {
    if (worker.running) return
    scope = newScope
    customUnit = Boolean(customized)
    query.text = ""
    installed = []
    registry = []
    selected = ""
    manifest = null
    configuration = null
    runtime = null
    settingReview = null
    showManifest = false
    message = ""
    diagnostic = ""
    refresh()
  }

  function request(action, preview, reviewed) {
    if (operation) return
    operation = action
    diagnostic = ""
    try {
      worker.command = Backend.plugin(scope, action, selected, preview, reviewed || manifest)
      worker.running = true
    } catch (error) {
      operation = ""
      failure(action, error)
    }
  }

  function refresh(checkRuntime) {
    if (operation) return
    refreshRuntime = checkRuntime !== false
    loaded = false
    manifest = null
    configuration = null
    if (refreshRuntime) runtime = null
    settingReview = null
    showManifest = false
    pending = ""
    message = ""
    request("list")
  }

  function choose(id) {
    if (operation) return
    selected = id
    settingReview = null
    showManifest = false
    configuration = null
    manifest = null
    message = ""
    pending = ""
    request("inspect")
  }

  function prepare(action) {
    if (operation || !loaded || customUnit || !chosen) return
    pending = action
    settingReview = null
    showManifest = true
    manifest = null
    configuration = null
    message = ""
    // Always obtain a fresh installed manifest for activation/removal, or
    // the bundled manifest when installing/updating, before confirmation.
    request("inspect", action === "update" ? "update" : action === "install")
  }

  function prepareSetting(field, value) {
    if (operation || pending || !loaded || customUnit || !configuration
        || configuration.source !== "installed" || configuration.enabled !== false
        || !configuration.reviewed_registry_variant || !Number.isSafeInteger(value)) return
    const actual = configuration.fields.find(f => f.key === field.key)
    if (!actual || actual.type !== "integer" || !actual.mutable_when_disabled
        || value < actual.minimum || value > actual.maximum || value === actual.value) return
    settingReview = {key:actual.key, old:actual.value, value:value}
    pending = "configure"
    showManifest = false
    message = ""
  }

  function cancelPending() {
    if (operation) return
    pending = ""
    settingReview = null
    showManifest = false
    choose(selected)
  }

  function confirmPending() {
    if (operation || !loaded || customUnit || !pending) return
    if (pending === "configure") {
      if (settingReview) request("configure", false, settingReview)
    } else if (manifest) request(pending)
  }

  function failure(action, detail) {
    pending = ""
    settingReview = null
    manifest = null
    configuration = null
    showManifest = false
    diagnostic = String(detail).slice(0, 4096)
    if (["install", "enable", "disable", "update", "remove", "configure"].includes(action)) {
      // A stale manifest or CAS failure must be reviewed again; never retry a write.
      loaded = false
      message = strings.t("pluginReviewAgain")
    } else message = strings.t("editorUnavailable")
  }

  function finishInventory() {
    loaded = true
    if (!chosen) selected = ""
    if (selected) Qt.callLater(() => root.request("inspect"))
  }

  Commons.Translations {
    id: strings
    directory: Qt.resolvedUrl("i18n")
  }

  Process {
    id: worker
    stdout: StdioCollector { id: output }
    stderr: StdioCollector { id: errors }
    onExited: function(code) {
      const action = root.operation
      root.operation = ""
      if (code !== 0) {
        if (action === "runtimes") {
          root.runtime = null
          root.finishInventory()
        } else root.failure(action, errors.text.trim())
        return
      }
      try {
        if (output.text.length > 2*1024*1024) throw new Error("Plugin response exceeds size limit")
        const result = JSON.parse(output.text)
        if (action === "list") {
          root.installed = Backend.pluginList(result.plugins, true)
          Qt.callLater(() => root.request("search"))
        } else if (action === "search") {
          root.registry = Backend.pluginList(result.plugins, false)
          if (root.refreshRuntime) Qt.callLater(() => root.request("runtimes"))
          else root.finishInventory()
        } else if (action === "runtimes") {
          root.runtime = Backend.runtimeAvailability(result)
          root.finishInventory()
        } else if (action === "inspect") {
          root.manifest = Backend.reviewedManifest(result, root.selected)
          if (!root.pending) Qt.callLater(() => root.request("config"))
        } else if (action === "config") {
          root.configuration = Backend.pluginConfiguration(result, root.selected)
        } else {
          root.pending = ""
          root.settingReview = null
          root.loaded = false
          Qt.callLater(() => { root.refresh(false); root.message = strings.t("pluginSaved") })
        }
      } catch (error) {
        if (action === "runtimes") { root.runtime = null; root.finishInventory() }
        else root.failure(action, error)
      }
    }
    onRunningChanged: if (!running && root.operation) Qt.callLater(function() {
      if (!running && root.operation) {
        const action = root.operation
        root.operation = ""
        root.failure(action, strings.t("editorUnavailable"))
      }
    })
  }

  ColumnLayout {
    anchors.fill: parent
    spacing: Commons.Style.space(10)
    RowLayout {
      Layout.fillWidth: true
      Ui.Button {
        text: strings.t("mountTree")
        focusable: true
        enabled: !root.operation
        onClicked: root.backRequested()
      }
      Text {
        Layout.fillWidth: true
        text: strings.t("pluginManager") + " · " + strings.t(root.scope)
        color: Commons.Color.foreground
        font.bold: true
        font.pixelSize: Commons.Style.font.body
      }
      Ui.Button {
        text: strings.t("reload")
        focusable: true
        enabled: !root.operation
        onClicked: root.refresh()
      }
    }
    Text {
      Layout.fillWidth: true
      text: strings.t(root.customUnit ? "pluginCustomUnit" : "pluginIntro")
      color: Commons.Color.muted
      wrapMode: Text.WordWrap
      font.pixelSize: Commons.Style.font.bodySmall
    }
    Text {
      Layout.fillWidth: true
      textFormat: Text.PlainText
      text: strings.t("pluginRuntimeStatus") + " · " + (root.runtime
        ? (root.runtime.supported ? strings.t("pluginRuntimeCount").arg(root.runtime.count)
          : strings.t("pluginRuntimeUnsupported").arg(root.runtime.platform))
        : strings.t("pluginRuntimeUnknown"))
      color: Commons.Color.muted
      wrapMode: Text.WordWrap
      font.pixelSize: Commons.Style.font.bodySmall
    }
    Ui.TextField {
      id: query
      Layout.fillWidth: true
      placeholderText: strings.t("pluginSearch")
    }
    RowLayout {
      Layout.fillWidth: true
      Layout.fillHeight: true
      Layout.alignment: Qt.AlignTop
      spacing: Commons.Style.space(12)
      ScrollView {
        Layout.preferredWidth: Commons.Style.space(215)
        Layout.fillHeight: true
        contentWidth: availableWidth
        clip: true
        ColumnLayout {
          width: parent.width
          Repeater {
            model: root.filtered
            delegate: Ui.Button {
              required property var modelData
              Layout.fillWidth: true
              bordered: root.selected === modelData.id
              text: modelData.id + "\n" + strings.t("pluginManifestVersion").arg(modelData.version) + " · " +
                strings.t(modelData.installed ? (modelData.enabled ? "pluginEnabled" : "pluginDisabled") : "pluginAvailable")
              focusable: true
              enabled: !root.operation && root.loaded
              onClicked: root.choose(modelData.id)
            }
          }
          Text {
            visible: !root.filtered.length
            text: strings.t(root.loaded ? "pluginEmpty" : "loading")
            color: Commons.Color.muted
            font.pixelSize: Commons.Style.font.bodySmall
          }
        }
      }
      ColumnLayout {
        Layout.fillWidth: true
        Layout.fillHeight: true
        Text {
          Layout.fillWidth: true
          textFormat: Text.PlainText
          text: root.manifest ? root.manifest.name
            : root.chosen ? root.chosen.name : strings.t("pluginChoose")
          color: Commons.Color.foreground
          font.bold: true
          font.pixelSize: Commons.Style.font.body
          wrapMode: Text.WordWrap
        }
        Text {
          Layout.fillWidth: true
          visible: Boolean(root.manifest) && Boolean(root.chosen)
          textFormat: Text.PlainText
          text: root.manifest && root.chosen ? strings.t("pluginKindResource") + " · " + root.manifest.id + " · "
            + strings.t("pluginManifestVersion").arg(root.manifest.version) + "\n"
            + strings.t(root.pending === "install" || root.pending === "update" || !root.chosen.installed
              ? "pluginSourceBundled" : "pluginSourceInstalled") : ""
          color: Commons.Color.muted
          font.pixelSize: Commons.Style.font.bodySmall
          wrapMode: Text.WrapAnywhere
        }
        Text {
          Layout.fillWidth: true
          visible: root.pending === "update" && Boolean(root.chosen) && Boolean(root.manifest)
          textFormat: Text.PlainText
          text: root.chosen && root.manifest ? root.chosen.version + " → " + root.manifest.version : ""
          color: Commons.Color.muted
          font.pixelSize: Commons.Style.font.bodySmall
        }
        Text {
          Layout.fillWidth: true
          visible: Boolean(root.manifest)
          textFormat: Text.PlainText
          text: root.manifest ? root.manifest.description + "\n" + root.manifest.homepage : ""
          color: Commons.Color.muted
          font.pixelSize: Commons.Style.font.bodySmall
          wrapMode: Text.Wrap
        }
        Text {
          Layout.fillWidth: true
          visible: root.pending === "" && Boolean(root.configuration)
          textFormat: Text.PlainText
          text: root.configuration ? strings.t("pluginTransport").arg(root.configuration.capabilities.transport.join(", "))
            + "\n" + strings.t("pluginRuntimeNotChecked")
            + (root.configuration.capabilities.stdio_runs_as_publisher ? "\n" + strings.t("pluginStdioWarning") : "") : ""
          color: Commons.Color.muted
          font.pixelSize: Commons.Style.font.bodySmall
          wrapMode: Text.WordWrap
        }
        ColumnLayout {
          Layout.fillWidth: true
          visible: root.pending === "" && Boolean(root.configuration) && root.configuration.fields.length > 0
          Text {
            text: strings.t("pluginSettings")
            color: Commons.Color.foreground
            font.bold: true
            font.pixelSize: Commons.Style.font.bodySmall
          }
          Repeater {
            model: root.configuration ? root.configuration.fields : []
            delegate: RowLayout {
              required property var modelData
              Layout.fillWidth: true
              visible: modelData.type === "integer"
              Text {
                textFormat: Text.PlainText
                text: modelData.key
                color: Commons.Color.foreground
              }
              Ui.TextField {
                id: setting
                Layout.fillWidth: true
                text: String(modelData.value)
                enabled: Boolean(root.configuration) && root.configuration.enabled === false && modelData.mutable_when_disabled && root.configuration.reviewed_registry_variant && !root.operation && !root.customUnit && root.loaded
              }
              Ui.Button {
                text: strings.t("pluginApplySetting")
                focusable: true
                enabled: setting.enabled && /^[0-9]+$/.test(setting.text) &&
                  Number(setting.text) >= modelData.minimum && Number(setting.text) <= modelData.maximum &&
                  Number(setting.text) !== modelData.value
                onClicked: root.prepareSetting(modelData, Number(setting.text))
              }
            }
          }
        }
        Ui.Button {
          visible: root.pending === "" && Boolean(root.manifest)
          text: strings.t(root.showManifest ? "pluginHideManifest" : "pluginShowManifest")
          focusable: true
          enabled: !root.operation
          onClicked: root.showManifest = !root.showManifest
        }
        Text {
          Layout.fillWidth: true
          visible: root.showManifest && Boolean(root.manifest)
          textFormat: Text.PlainText
          text: root.manifest ? "SHA-256 · " + root.manifest.fingerprint : ""
          color: Commons.Color.muted
          font.pixelSize: Commons.Style.font.bodySmall
          wrapMode: Text.WrapAnywhere
        }
        ScrollView {
          Layout.fillWidth: true
          Layout.fillHeight: true
          visible: root.showManifest && Boolean(root.manifest)
          contentWidth: availableWidth
          clip: true
          TextArea {
            readOnly: true
            selectByMouse: true
            textFormat: TextEdit.PlainText
            text: root.manifest ? root.manifest.config : ""
            wrapMode: TextEdit.WrapAnywhere
            font.family: "monospace"
            font.pixelSize: Commons.Style.font.bodySmall
            color: Commons.Color.foreground
            background: Rectangle { color: "transparent" }
          }
        }
        Text {
          Layout.fillWidth: true
          visible: root.pending !== ""
          textFormat: Text.PlainText
          text: root.pending === "configure" && root.settingReview
            ? strings.t("pluginConfirm.configure").arg(root.settingReview.key).arg(root.settingReview.old).arg(root.settingReview.value)
            : strings.t("pluginConfirm." + root.pending)
          color: Commons.Color.foreground
          font.pixelSize: Commons.Style.font.bodySmall
          wrapMode: Text.WordWrap
        }
        RowLayout {
          Layout.fillWidth: true
          visible: root.pending !== ""
          Ui.Button {
            text: strings.t("pluginCancel")
            focusable: true
            enabled: !root.operation
            onClicked: root.cancelPending()
          }
          Ui.Button {
            text: strings.t("pluginConfirmAction")
            focusable: true
            bordered: true
            enabled: !root.operation && root.loaded && !root.customUnit && (root.pending === "configure" ? Boolean(root.settingReview) : Boolean(root.manifest))
            onClicked: root.confirmPending()
          }
        }
        Flow {
          Layout.fillWidth: true
          visible: root.pending === "" && Boolean(root.chosen)
          spacing: Commons.Style.space(5)
          Repeater {
            model: ["install", "enable", "disable", "update", "remove"]
            delegate: Ui.Button {
              required property string modelData
              text: strings.t("pluginAction." + modelData)
              focusable: true
              visible: root.chosen ? (modelData === "install" ? !root.chosen.installed && root.chosen.available :
                root.chosen.installed && (modelData === "enable" ? !root.chosen.enabled :
                modelData === "disable" ? root.chosen.enabled :
                modelData === "update" ? root.chosen.available : true)) : false
              enabled: root.loaded && !root.operation && !root.customUnit
              onClicked: root.prepare(modelData)
            }
          }
        }
      }
    }
    Text {
      Layout.fillWidth: true
      textFormat: Text.PlainText
      text: root.message + (root.diagnostic ? "\n" + root.diagnostic : "")
      visible: text.trim() !== ""
      color: root.diagnostic ? Commons.Color.urgent : Commons.Color.muted
      wrapMode: Text.Wrap
      font.pixelSize: Commons.Style.font.bodySmall
    }
  }
}
