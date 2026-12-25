import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import QtQuick.Dialogs
import Quickshell.Io
import qs.Commons as Commons
import qs.Ui as Ui
import "Backend.js" as Backend

FocusScope {
  id: root

  signal backRequested()
  signal configRequested()
  property string scope: "user"
  property bool customUnit: false
  property var installed: []
  property var registry: []
  property string selected: ""
  property string activeFilter: "all"
  property var manifest: null
  property var configuration: null
  property var runtime: null
  property var settingReview: null
  property string importPath: ""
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
  readonly property int installedCount: rows.filter(r => r.installed).length
  readonly property int enabledCount: rows.filter(r => r.installed && r.enabled).length
  readonly property int updatesCount: rows.filter(r => r.hasUpdate).length
  readonly property int availableCount: rows.filter(r => !r.installed).length
  readonly property var filtered: rows.filter(row => {
    if (activeFilter === "installed" && !row.installed) return false
    if (activeFilter === "available" && row.installed) return false
    if (activeFilter === "updates" && !row.hasUpdate) return false
    const q = query.text.trim().toLowerCase()
    if (!q) return true
    return [row.id, row.name, row.description].join(" ").toLowerCase().includes(q)
  })

  function openFor(newScope, customized) {
    if (worker.running) return
    scope = newScope
    customUnit = Boolean(customized)
    query.text = ""
    activeFilter = "all"
    installed = []
    registry = []
    selected = ""
    manifest = null
    configuration = null
    runtime = null
    settingReview = null
    importPath = ""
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
      const targetId = action === "inspect_file" ? preview : selected
      const targetPreview = (action === "install_file" || action === "update_file") ? importPath : preview
      worker.command = Backend.plugin(scope, action, targetId, targetPreview, reviewed || manifest)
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
    importPath = ""
    showManifest = false
    pending = ""
    message = ""
    request("list")
  }

  function choose(id) {
    if (operation) return
    selected = id
    settingReview = null
    importPath = ""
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
    importPath = ""
    showManifest = true
    manifest = null
    configuration = null
    message = ""
    request("inspect", action === "update" ? "update" : action === "install")
  }

  function prepareImport(filePath) {
    if (operation || !loaded || customUnit || !filePath) return
    importPath = filePath
    settingReview = null
    showManifest = true
    manifest = null
    configuration = null
    message = ""
    pending = "install_file"
    request("inspect_file", filePath)
  }

  function prepareSetting(field, value) {
    if (operation || pending || !loaded || customUnit || !configuration
        || configuration.source !== "installed" || configuration.enabled !== false
        || !configuration.reviewed_registry_variant || !Number.isSafeInteger(value)) return
    const actual = configuration.fields.find(f => f.key === field.key)
    if (!actual || actual.type !== "integer" || !actual.mutable_when_disabled
        || value < actual.minimum || value > actual.maximum || value === actual.value) return
    settingReview = {key: actual.key, old: actual.value, value: value}
    pending = "configure"
    showManifest = false
    message = ""
  }

  function cancelPending() {
    if (operation) return
    pending = ""
    settingReview = null
    importPath = ""
    showManifest = false
    if (selected) choose(selected)
    else { manifest = null; configuration = null }
  }

  function confirmPending() {
    if (operation || !loaded || customUnit || !pending) return
    if (pending === "configure") {
      if (settingReview) request("configure", false, settingReview)
    } else if (pending === "install_file" || pending === "update_file") {
      if (manifest && importPath) request(pending, importPath, manifest)
    } else if (manifest) {
      request(pending)
    }
  }

  function failure(action, detail) {
    pending = ""
    settingReview = null
    importPath = ""
    manifest = null
    configuration = null
    showManifest = false
    diagnostic = String(detail).slice(0, 4096)
    if (["install", "enable", "disable", "update", "remove", "configure", "install_file", "update_file"].includes(action)) {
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

  FileDialog {
    id: manifestPicker
    title: strings.t("pluginImportTitle")
    nameFilters: ["Plugin manifest (*.json)"]
    onAccepted: {
      const local = decodeURIComponent(String(selectedFile).replace(/^file:\/\//, ""))
      root.prepareImport(local)
    }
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
        if (output.text.length > 2 * 1024 * 1024) throw new Error("Plugin response exceeds size limit")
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
        } else if (action === "inspect_file") {
          root.manifest = Backend.reviewedManifest(result, "")
          root.selected = root.manifest.id
          const existing = root.installed.some(item => item.id === root.manifest.id)
          root.pending = existing ? "update_file" : "install_file"
        } else if (action === "config") {
          root.configuration = Backend.pluginConfiguration(result, root.selected)
        } else {
          root.pending = ""
          root.settingReview = null
          root.importPath = ""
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

  component MutedDetail: Text {
    Layout.fillWidth: true
    textFormat: Text.PlainText
    color: Commons.Color.muted
    font.pixelSize: Commons.Style.font.bodySmall
  }

  component StatusPill: Rectangle {
    property string label: ""
    property color tint: Commons.Color.muted
    implicitWidth: pillText.implicitWidth + Commons.Style.space(14)
    implicitHeight: pillText.implicitHeight + Commons.Style.space(6)
    radius: height / 2
    color: Qt.alpha(tint, 0.14)
    border.width: 1
    border.color: Qt.alpha(tint, 0.35)
    Text {
      id: pillText
      anchors.centerIn: parent
      text: parent.label
      textFormat: Text.PlainText
      color: parent.tint
      font.pixelSize: Math.max(10, Commons.Style.font.bodySmall - 1)
      font.bold: true
    }
  }

  ColumnLayout {
    anchors.fill: parent
    spacing: Commons.Style.space(9)

    // Top bar
    RowLayout {
      Layout.fillWidth: true
      spacing: Commons.Style.space(6)
      Ui.Button {
        text: "‹ " + strings.t("mountTree")
        focusable: true
        enabled: !root.operation
        onClicked: root.backRequested()
      }
      Text {
        Layout.fillWidth: true
        text: strings.t("pluginManager") + " · " + strings.t(root.scope)
        color: Commons.Color.foreground
        font.bold: true
        font.pixelSize: Commons.Style.font.body * 1.08
        elide: Text.ElideRight
      }
      Ui.Button {
        text: strings.t("pluginEditToml")
        focusable: true
        enabled: !root.operation
        onClicked: root.configRequested()
      }
      Ui.Button {
        text: strings.t("pluginImportLocal")
        focusable: true
        enabled: !root.operation && root.loaded && !root.customUnit
        onClicked: manifestPicker.open()
      }
      Ui.Button {
        text: strings.t("reload")
        focusable: true
        enabled: !root.operation
        onClicked: root.refresh()
      }
    }

    // Summary + Runtime info bar
    Rectangle {
      Layout.fillWidth: true
      implicitHeight: summaryRow.implicitHeight + Commons.Style.space(12)
      radius: Commons.Style.space(8)
      color: Qt.alpha(Commons.Color.foreground, 0.04)
      border.width: 1
      border.color: Qt.alpha(Commons.Color.foreground, 0.1)
      ColumnLayout {
        id: summaryRow
        anchors.fill: parent
        anchors.margins: Commons.Style.space(7)
        spacing: Commons.Style.space(3)
        Text {
          Layout.fillWidth: true
          text: strings.t("pluginStatSummary")
            .arg(root.installedCount).arg(root.enabledCount)
            .arg(root.updatesCount).arg(root.availableCount)
          color: Commons.Color.foreground
          font.bold: true
          font.pixelSize: Commons.Style.font.bodySmall
          elide: Text.ElideRight
        }
        MutedDetail {
          text: (root.customUnit ? strings.t("pluginCustomUnit") + " · " : "") + strings.t("pluginRuntimeStatus") + " · " + (root.runtime
            ? (root.runtime.supported ? strings.t("pluginRuntimeCount").arg(root.runtime.count)
              : strings.t("pluginRuntimeUnsupported").arg(root.runtime.platform))
            : strings.t("pluginRuntimeUnknown"))
          wrapMode: Text.WordWrap
        }
      }
    }

    // Filter pills + search row
    RowLayout {
      Layout.fillWidth: true
      spacing: Commons.Style.space(6)
      Repeater {
        model: [
          {id: "all", key: "pluginFilterAll"},
          {id: "installed", key: "pluginFilterInstalled"},
          {id: "available", key: "pluginFilterAvailable"},
          {id: "updates", key: "pluginFilterUpdates"}
        ]
        delegate: Ui.Button {
          required property var modelData
          text: strings.t(modelData.key)
          bordered: root.activeFilter === modelData.id
          focusable: true
          enabled: !root.operation
          onClicked: root.activeFilter = modelData.id
        }
      }
      Ui.TextField {
        id: query
        Layout.fillWidth: true
        placeholderText: strings.t("pluginSearch")
      }
    }

    // Master-detail split view
    RowLayout {
      Layout.fillWidth: true
      Layout.fillHeight: true
      spacing: Commons.Style.space(12)

      // Left plugin card list
      Rectangle {
        Layout.preferredWidth: Commons.Style.space(240)
        Layout.fillHeight: true
        radius: Commons.Style.space(8)
        color: Qt.alpha(Commons.Color.foreground, 0.03)
        border.width: 1
        border.color: Qt.alpha(Commons.Color.foreground, 0.1)

        ScrollView {
          anchors.fill: parent
          anchors.margins: Commons.Style.space(6)
          contentWidth: availableWidth
          clip: true
          ColumnLayout {
            width: parent.width
            spacing: Commons.Style.space(6)
            Repeater {
              model: root.filtered
              delegate: Rectangle {
                id: card
                required property var modelData
                readonly property bool active: root.selected === modelData.id
                Layout.fillWidth: true
                implicitHeight: cardBody.implicitHeight + Commons.Style.space(14)
                radius: Commons.Style.space(7)
                color: active ? Qt.alpha(Commons.Color.accent, 0.16)
                  : cardMouse.containsMouse ? Qt.alpha(Commons.Color.foreground, 0.07)
                  : Qt.alpha(Commons.Color.foreground, 0.03)
                border.width: 1
                border.color: active ? Commons.Color.accent : Qt.alpha(Commons.Color.foreground, 0.1)

                Rectangle {
                  visible: card.active
                  width: 3
                  radius: 2
                  anchors.left: parent.left
                  anchors.top: parent.top
                  anchors.bottom: parent.bottom
                  anchors.margins: 4
                  color: Commons.Color.accent
                }

                ColumnLayout {
                  id: cardBody
                  anchors.fill: parent
                  anchors.leftMargin: Commons.Style.space(10)
                  anchors.rightMargin: Commons.Style.space(8)
                  anchors.topMargin: Commons.Style.space(7)
                  anchors.bottomMargin: Commons.Style.space(7)
                  spacing: Commons.Style.space(4)

                  RowLayout {
                    Layout.fillWidth: true
                    spacing: Commons.Style.space(6)
                    Rectangle {
                      width: 8; height: 8; radius: 4
                      color: modelData.installed
                        ? (modelData.enabled ? Commons.Color.accent : Commons.Color.muted)
                        : Qt.alpha(Commons.Color.foreground, 0.25)
                    }
                    Text {
                      Layout.fillWidth: true
                      text: modelData.name
                      textFormat: Text.PlainText
                      color: Commons.Color.foreground
                      font.bold: true
                      font.pixelSize: Commons.Style.font.bodySmall
                      elide: Text.ElideRight
                    }
                  }

                  RowLayout {
                    Layout.fillWidth: true
                    spacing: Commons.Style.space(5)
                    Text {
                      text: "v" + modelData.version
                      textFormat: Text.PlainText
                      color: Commons.Color.muted
                      font.family: "monospace"
                      font.pixelSize: Math.max(10, Commons.Style.font.bodySmall - 1)
                    }
                    Item { Layout.fillWidth: true }
                    StatusPill {
                      label: modelData.hasUpdate
                        ? strings.t("pluginUpdateBadge").arg(modelData.version).arg(modelData.registryVersion)
                        : strings.t(modelData.installed ? (modelData.enabled ? "pluginEnabled" : "pluginDisabled") : "pluginAvailable")
                      tint: modelData.hasUpdate ? Commons.Color.urgent
                        : modelData.installed ? (modelData.enabled ? Commons.Color.accent : Commons.Color.muted)
                        : Commons.Color.muted
                    }
                  }
                }

                MouseArea {
                  id: cardMouse
                  anchors.fill: parent
                  hoverEnabled: true
                  cursorShape: Qt.PointingHandCursor
                  enabled: !root.operation && root.loaded
                  onClicked: root.choose(modelData.id)
                }
              }
            }
            Text {
              visible: !root.filtered.length
              Layout.fillWidth: true
              horizontalAlignment: Text.AlignHCenter
              text: strings.t(root.loaded ? "pluginEmpty" : "loading")
              color: Commons.Color.muted
              font.pixelSize: Commons.Style.font.bodySmall
              padding: Commons.Style.space(16)
            }
          }
        }
      }

      // Right details & action panel
      Rectangle {
        Layout.fillWidth: true
        Layout.fillHeight: true
        radius: Commons.Style.space(8)
        color: Qt.alpha(Commons.Color.foreground, 0.03)
        border.width: 1
        border.color: Qt.alpha(Commons.Color.foreground, 0.1)

        ColumnLayout {
          anchors.fill: parent
          anchors.margins: Commons.Style.space(12)
          spacing: Commons.Style.space(8)

          RowLayout {
            Layout.fillWidth: true
            spacing: Commons.Style.space(8)
            Text {
              Layout.fillWidth: true
              textFormat: Text.PlainText
              text: root.manifest ? root.manifest.name
                : root.chosen ? root.chosen.name : strings.t("pluginChoose")
              color: Commons.Color.foreground
              font.bold: true
              font.pixelSize: Commons.Style.font.body * 1.1
              wrapMode: Text.WordWrap
            }
            StatusPill {
              visible: Boolean(root.chosen)
              label: root.chosen ? strings.t(root.chosen.installed ? (root.chosen.enabled ? "pluginEnabled" : "pluginDisabled") : "pluginAvailable") : ""
              tint: root.chosen && root.chosen.installed && root.chosen.enabled ? Commons.Color.accent : Commons.Color.muted
            }
          }

          Flow {
            Layout.fillWidth: true
            visible: Boolean(root.manifest)
            spacing: Commons.Style.space(6)
            StatusPill {
              label: root.manifest ? root.manifest.id : ""
              tint: Commons.Color.muted
            }
            StatusPill {
              label: root.manifest ? "v" + root.manifest.version : ""
              tint: Commons.Color.accent
            }
            StatusPill {
              visible: Boolean(root.chosen && root.chosen.hasUpdate)
              label: root.chosen ? strings.t("pluginUpdateBadge").arg(root.chosen.version).arg(root.chosen.registryVersion) : ""
              tint: Commons.Color.urgent
            }
          }

          MutedDetail {
            visible: Boolean(root.manifest)
            text: root.manifest ? root.manifest.description + (root.manifest.homepage ? "\n" + root.manifest.homepage : "") : ""
            wrapMode: Text.Wrap
          }

          MutedDetail {
            visible: root.pending === "" && Boolean(root.configuration)
            text: root.configuration ? strings.t("pluginTransport").arg(root.configuration.capabilities.transport.join(", "))
              + "\n" + strings.t("pluginRuntimeNotChecked")
              + (root.configuration.capabilities.stdio_runs_as_publisher ? "\n" + strings.t("pluginStdioWarning") : "") : ""
            wrapMode: Text.WordWrap
          }

          // Primary action bar
          Flow {
            Layout.fillWidth: true
            visible: root.pending === "" && Boolean(root.chosen)
            spacing: Commons.Style.space(6)
            Repeater {
              model: ["install", "enable", "disable", "update", "remove"]
              delegate: Ui.Button {
                required property string modelData
                text: strings.t("pluginAction." + modelData)
                bordered: modelData === "install" || modelData === "enable" || (modelData === "update" && Boolean(root.chosen && root.chosen.hasUpdate))
                focusable: true
                visible: root.chosen ? (modelData === "install" ? !root.chosen.installed && root.chosen.available :
                  root.chosen.installed && (modelData === "enable" ? !root.chosen.enabled :
                  modelData === "disable" ? root.chosen.enabled :
                  modelData === "update" ? root.chosen.available : true)) : false
                enabled: root.loaded && !root.operation && !root.customUnit
                onClicked: root.prepare(modelData)
              }
            }
            Ui.Button {
              visible: Boolean(root.manifest)
              text: strings.t(root.showManifest ? "pluginHideManifest" : "pluginShowManifest")
              focusable: true
              enabled: !root.operation
              onClicked: root.showManifest = !root.showManifest
            }
          }

          // Typed plugin settings card
          Rectangle {
            Layout.fillWidth: true
            visible: root.pending === "" && Boolean(root.configuration) && root.configuration.fields.length > 0
            implicitHeight: settingsCol.implicitHeight + Commons.Style.space(14)
            radius: Commons.Style.space(7)
            color: Qt.alpha(Commons.Color.foreground, 0.04)
            border.width: 1
            border.color: Qt.alpha(Commons.Color.foreground, 0.1)
            ColumnLayout {
              id: settingsCol
              anchors.fill: parent
              anchors.margins: Commons.Style.space(8)
              spacing: Commons.Style.space(6)
              RowLayout {
                Layout.fillWidth: true
                Text {
                  Layout.fillWidth: true
                  text: strings.t("pluginSettings")
                  color: Commons.Color.foreground
                  font.bold: true
                  font.pixelSize: Commons.Style.font.bodySmall
                }
                Ui.Button {
                  visible: Boolean(root.configuration && root.configuration.source === "installed" && root.configuration.enabled === true)
                  text: strings.t("pluginDisableToEdit")
                  focusable: true
                  enabled: root.loaded && !root.operation && !root.customUnit
                  onClicked: root.prepare("disable")
                }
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
                    font.family: "monospace"
                  }
                  Ui.TextField {
                    id: setting
                    Layout.fillWidth: true
                    text: String(modelData.value)
                    enabled: Boolean(root.configuration) && root.configuration.enabled === false && modelData.mutable_when_disabled && root.configuration.reviewed_registry_variant && !root.operation && !root.customUnit && root.loaded
                  }
                  Ui.Button {
                    text: strings.t("pluginApplySetting")
                    bordered: true
                    focusable: true
                    enabled: setting.enabled && /^[0-9]+$/.test(setting.text) &&
                      Number(setting.text) >= modelData.minimum && Number(setting.text) <= modelData.maximum &&
                      Number(setting.text) !== modelData.value
                    onClicked: root.prepareSetting(modelData, Number(setting.text))
                  }
                }
              }
            }
          }

          // Pending confirmation card
          Rectangle {
            Layout.fillWidth: true
            visible: root.pending !== ""
            implicitHeight: confirmCol.implicitHeight + Commons.Style.space(14)
            radius: Commons.Style.space(7)
            color: Qt.alpha(Commons.Color.accent, 0.1)
            border.width: 1
            border.color: Commons.Color.accent
            ColumnLayout {
              id: confirmCol
              anchors.fill: parent
              anchors.margins: Commons.Style.space(8)
              spacing: Commons.Style.space(6)
              Text {
                Layout.fillWidth: true
                textFormat: Text.PlainText
                text: root.pending === "configure" && root.settingReview
                  ? strings.t("pluginConfirm.configure").arg(root.settingReview.key).arg(root.settingReview.old).arg(root.settingReview.value)
                  : strings.t("pluginConfirm." + root.pending)
                color: Commons.Color.foreground
                font.pixelSize: Commons.Style.font.bodySmall
                wrapMode: Text.WordWrap
              }
              MutedDetail {
                visible: root.pending === "update" && Boolean(root.chosen) && Boolean(root.manifest)
                text: root.chosen && root.manifest ? root.chosen.version + " → " + root.manifest.version : ""
              }
              RowLayout {
                Layout.fillWidth: true
                spacing: Commons.Style.space(6)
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
            }
          }

          MutedDetail {
            visible: root.showManifest && Boolean(root.manifest)
            text: root.manifest ? "SHA-256 · " + root.manifest.fingerprint : ""
            wrapMode: Text.WrapAnywhere
          }

          ScrollView {
            Layout.fillWidth: true
            Layout.fillHeight: true
            visible: root.showManifest && Boolean(root.manifest)
            contentWidth: availableWidth
            clip: true
            background: Rectangle {
              color: Qt.alpha(Commons.Color.foreground, 0.04)
              border.color: Qt.alpha(Commons.Color.foreground, 0.14)
              radius: Commons.Style.space(6)
            }
            TextArea {
              readOnly: true
              selectByMouse: true
              textFormat: TextEdit.PlainText
              text: root.manifest ? root.manifest.config : ""
              wrapMode: TextEdit.WrapAnywhere
              font.family: "monospace"
              font.pixelSize: Commons.Style.font.bodySmall
              color: Commons.Color.foreground
              padding: Commons.Style.space(8)
              background: null
            }
          }

          Item { Layout.fillHeight: !root.showManifest }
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
