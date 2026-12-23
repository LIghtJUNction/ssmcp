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
      pending = ""
      manifest = null
      diagnostic = String(error)
    }
  }

  function refresh() {
    if (operation) return
    loaded = false
    manifest = null
    configuration = null
    pending = ""
    request("list")
  }

  function choose(id) {
    if (operation) return
    selected = id
    configuration = null
    manifest = null
    message = ""
    pending = ""
    request("inspect")
  }

  function prepare(action) {
    if (operation || !loaded || customUnit || !chosen) return
    pending = action
    manifest = null
    configuration = null
    message = ""
    // Always obtain a fresh installed manifest for activation/removal, or
    // the bundled manifest when installing/updating, before confirmation.
    request("inspect", action === "update" ? "update" : action === "install")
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
        root.message = strings.t("editorError").arg(code)
        root.diagnostic = errors.text.trim()
        root.pending = ""
        root.manifest = null
        return
      }
      try {
        const result = JSON.parse(output.text)
        if (action === "list") {
          if (!Array.isArray(result.plugins)) throw new Error("Invalid plugin list")
          root.installed = result.plugins
          Qt.callLater(() => root.request("search"))
        } else if (action === "search") {
          if (!Array.isArray(result.plugins)) throw new Error("Invalid plugin registry")
          root.registry = result.plugins
          root.loaded = true
          if (!root.chosen) root.selected = ""
          if (root.selected) Qt.callLater(() => root.request("inspect"))
        } else if (action === "inspect") {
          if (result.manifest?.id !== root.selected || typeof result.manifest.config !== "string"
              || !/^[a-f0-9]{64}$/.test(result.fingerprint))
            throw new Error("Unexpected reviewed manifest")
          root.manifest = Object.assign({}, result.manifest, {fingerprint: result.fingerprint})
          if (!root.pending) Qt.callLater(() => root.request("config"))
        } else if (action === "config") {
          if (result.id !== root.selected || !Array.isArray(result.fields))
            throw new Error("Unexpected settings schema")
          root.configuration = result
        } else {
          root.pending = ""
          root.message = strings.t("pluginSaved")
          Qt.callLater(root.refresh)
        }
      } catch (error) {
        root.message = strings.t("editorUnavailable")
        root.diagnostic = String(error)
        root.pending = ""
        root.manifest = null
      }
    }
    onRunningChanged: if (!running && root.operation) Qt.callLater(function() {
      if (!running && root.operation) {
        root.operation = ""
        root.pending = ""
        root.message = strings.t("editorUnavailable")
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
              text: modelData.id + "\n" + modelData.version + " · " +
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
          text: root.manifest ? root.manifest.name + " · " + root.manifest.version
            : root.chosen ? root.chosen.name : strings.t("pluginChoose")
          color: Commons.Color.foreground
          font.bold: true
          font.pixelSize: Commons.Style.font.body
          wrapMode: Text.WordWrap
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
                text: modelData.key
                color: Commons.Color.foreground
              }
              Ui.TextField {
                id: setting
                Layout.fillWidth: true
                text: String(modelData.value)
                enabled: Boolean(root.configuration) && root.configuration.enabled === false && !root.operation && !root.customUnit
              }
              Ui.Button {
                text: strings.t("pluginApplySetting")
                focusable: true
                enabled: setting.enabled && /^[0-9]+$/.test(setting.text) &&
                  Number(setting.text) >= modelData.minimum && Number(setting.text) <= modelData.maximum &&
                  Number(setting.text) !== modelData.value
                onClicked: root.request("configure", false, {
                  key: modelData.key, old: modelData.value, value: Number(setting.text)
                })
              }
            }
          }
        }
        ScrollView {
          Layout.fillWidth: true
          Layout.fillHeight: true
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
          text: strings.t("pluginConfirm." + root.pending)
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
            onClicked: { root.pending = ""; root.choose(root.selected) }
          }
          Ui.Button {
            text: strings.t("pluginConfirmAction")
            focusable: true
            bordered: true
            enabled: !root.operation && Boolean(root.manifest) && !root.customUnit
            onClicked: root.request(root.pending)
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
