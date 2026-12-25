import QtQuick
import QtQuick.Layouts
import qs.Commons as Commons
import qs.Ui as Ui

Ui.BarWidget {
  id: root
  moduleName: "io.github.lightjunction.ssmcp"
  property bool editing: false
  property bool showingToml: false
  property bool showingPlugins: false
  property bool logging: false
  property string logScope: "user"
  property string logUnit: ""

  implicitWidth: button.implicitWidth
  implicitHeight: button.implicitHeight

  Commons.Translations {
    id: strings
    directory: Qt.resolvedUrl("i18n")
  }

  Unit { id: systemUnit; scope: "system" }
  Unit { id: userUnit; scope: "user" }

  function refresh() {
    systemUnit.refresh()
    userUnit.refresh()
  }

  readonly property bool opened: panel.open

  function showMounts(unit) {
    root.editing = true
    root.showingToml = false
    root.showingPlugins = false
    root.logging = false
    mountTree.openFor(unit.scope, unit.customUnit)
  }

  function showPlugins(unit) {
    root.editing = true
    root.showingToml = false
    root.showingPlugins = true
    root.logging = false
    plugins.openFor(unit.scope, unit.customUnit)
  }

  function showConfig(unit) {
    root.editing = true
    root.showingToml = true
    root.showingPlugins = false
    root.logging = false
    editor.openFor(unit.scope, unit.customUnit)
  }

  function open() {
    if (panel.open && root.editing) return
    showMounts(userUnit)
    panel.open = true
    refresh()
  }

  function close() {
    panel.open = false
  }

  function showServices() {
    if (panel.open && !root.editing && !root.logging) {
      close()
      return
    }
    root.editing = false
    root.logging = false
    panel.open = true
    refresh()
  }

  Component.onCompleted: refresh()

  Timer {
    interval: panel.open ? 2000 : 10000
    running: true
    repeat: true
    onTriggered: root.refresh()
  }

  Ui.BarIconButton {
    id: button
    anchors.fill: parent
    bar: root.bar
    text: "󰒋"
    active: systemUnit.anyRunning || userUnit.anyRunning
    tooltipText: strings.t("statusTooltip")
      .arg(strings.t("system")).arg(strings.t("state." + (systemUnit.activeState || "unknown")))
      .arg(strings.t("user")).arg(strings.t("state." + (userUnit.activeState || "unknown")))
    onPressed: function(mouseButton) {
      if (mouseButton === Qt.LeftButton) {
        if (panel.open && root.editing) root.close()
        else root.open()
      } else if (mouseButton === Qt.RightButton) {
        root.showServices()
      }
    }
  }

  Ui.KeyboardPanel {
    id: panel
    anchorItem: button
    owner: root
    bar: root.bar
    centerOnBar: root.editing || root.logging
    // Keep the manager's outline neutral without changing the user's shell theme.
    borderSpec: root.editing && !root.showingToml && !root.showingPlugins
      ? Commons.Border.flat(Qt.alpha(Commons.Color.foreground, 0.18), 1)
      : Commons.Border.surfaceSpec("popups", "border", Commons.Color.popups.border, Math.max(1, Commons.Style.space(2)))
    focusTarget: root.editing ? (root.showingToml ? editor.focusItem : root.showingPlugins ? plugins.focusItem : mountTree.focusItem) : root.logging ? serviceLog : body
    contentWidth: fittedContentWidth(Commons.Style.space(root.editing || root.logging ? 840 : 540))
    contentHeight: fittedContentHeight(root.editing || root.logging
      ? Commons.Style.space(610) : body.implicitHeight)
    onOpenChanged: if (!open) root.logging = false

    ColumnLayout {
      id: body
      visible: !root.editing && !root.logging
      Keys.onEscapePressed: panel.close()
      anchors.left: parent.left
      anchors.right: parent.right
      spacing: Commons.Style.space(10)

      Text {
        text: strings.t("service")
        color: Commons.Color.foreground
        font.pixelSize: Commons.Style.font.body
        font.bold: true
      }

      ServiceRow { unit: userUnit; other: systemUnit }
      ServiceRow { unit: systemUnit; other: userUnit }

      Text {
        Layout.fillWidth: true
        wrapMode: Text.WordWrap
        text: strings.t("singleService")
        color: Commons.Color.muted
        font.pixelSize: Commons.Style.font.body
      }
    }

    MountTree {
      id: mountTree
      anchors.fill: parent
      visible: root.editing && !root.showingToml && !root.showingPlugins
      Keys.onEscapePressed: root.editing = false
      onBackRequested: root.editing = false
      onPluginsRequested: {
        root.showingPlugins = true
        plugins.openFor(mountTree.scope, mountTree.customUnit)
      }
      onTextRequested: {
        root.showingToml = true
        editor.openFor(mountTree.scope, mountTree.customUnit)
      }
    }

    PluginManager {
      id: plugins
      anchors.fill: parent
      visible: root.editing && root.showingPlugins
      Keys.onEscapePressed: if (!plugins.operation) plugins.backRequested()
      onBackRequested: {
        root.showingPlugins = false
        mountTree.openFor(plugins.scope, plugins.customUnit)
      }
      onConfigRequested: {
        root.showingPlugins = false
        root.showingToml = true
        editor.openFor(plugins.scope, plugins.customUnit)
      }
    }

    ConfigEditor {
      id: editor
      anchors.fill: parent
      visible: root.editing && root.showingToml
      Keys.onEscapePressed: editor.back()
      onBackRequested: {
        root.showingToml = false
        mountTree.openFor(editor.scope, editor.customUnit)
      }
      onPluginsRequested: {
        root.showingToml = false
        root.showingPlugins = true
        plugins.openFor(editor.scope, editor.customUnit)
      }
    }

    ServiceLog {
      id: serviceLog
      anchors.fill: parent
      visible: root.logging
      opened: root.logging && panel.open
      scope: root.logScope
      unit: root.logUnit
      Keys.onEscapePressed: root.logging = false
      onBackRequested: root.logging = false
    }
  }

  component ServiceRow: ColumnLayout {
    id: row
    required property Unit unit
    required property Unit other
    property bool choosingTarget: false
    spacing: Commons.Style.space(4)

    RowLayout {
      Layout.fillWidth: true

      ColumnLayout {
        Layout.fillWidth: true
        spacing: Commons.Style.space(2)

        Text {
          text: strings.t(row.unit.scope)
          color: Commons.Color.foreground
          font.pixelSize: Commons.Style.font.body
          font.bold: true
        }

        Text {
          text: row.unit.checkingStop ? strings.t("state.deactivating")
            : row.unit.loadState === "not-found" ? strings.t("missing")
            : strings.t("state." + (row.unit.activeState || "unknown"), row.unit.activeState)
          color: row.unit.running ? Commons.Color.accent : Commons.Color.foreground
          font.pixelSize: Commons.Style.font.body
        }
      }

      Ui.Button {
        text: strings.t("mountTree")
        focusable: true
        onClicked: root.showMounts(row.unit)
      }

      Ui.Button {
        text: strings.t("plugins")
        focusable: true
        onClicked: root.showPlugins(row.unit)
      }

      Ui.Button {
        text: strings.t("tomlEditor")
        focusable: true
        onClicked: root.showConfig(row.unit)
      }

      Ui.Button {
        text: strings.t("journal")
        focusable: true
        onClicked: {
          root.logScope = row.unit.scope
          root.logUnit = row.unit.name
          root.logging = true
        }
      }

      Ui.Button {
        text: strings.t(row.unit.running ? "stop" : "start")
        tooltipText: row.unit.running ? strings.t("stopHint") : ""
        bordered: true
        focusable: true
        enabled: !row.unit.busy && (row.unit.running
          ? row.unit.activeState !== "deactivating"
          : row.unit.loadState === "loaded" && !row.unit.anyRunning && !row.other.anyRunning && !row.other.busy)
        opacity: enabled ? 1 : 0.45
        onClicked: row.unit.change(row.unit.running ? "stop" : "start")
      }
    }

    RowLayout {
      Layout.fillWidth: true

      Ui.Dropdown {
        Layout.fillWidth: true
        showLabel: false
        enabled: !row.unit.busy
        value: row.unit.name
        options: row.unit.options
        onChanged: function(unit) { row.unit.select(unit) }
      }

      Ui.Button {
        text: strings.t("chooseTarget")
        focusable: true
        enabled: !row.unit.busy
        onClicked: {
          row.choosingTarget = !row.choosingTarget
          if (row.choosingTarget) targetInput.forceActiveFocus()
        }
      }
    }

    RowLayout {
      Layout.fillWidth: true
      visible: row.choosingTarget

      Ui.TextField {
        id: targetInput
        Layout.fillWidth: true
        placeholderText: strings.t("targetHint")
        onAccepted: useTarget.clicked()
      }

      Ui.Button {
        id: useTarget
        focusable: true
        text: strings.t("useTarget")
        enabled: targetInput.text.trim() !== "" && !row.unit.busy
        onClicked: {
          if (!enabled) return
          row.unit.selectTarget(targetInput.text)
          row.choosingTarget = false
        }
      }
    }

    Text {
      Layout.fillWidth: true
      visible: text !== ""
      wrapMode: Text.Wrap
      textFormat: Text.PlainText
      text: row.unit.error || (row.unit.restarted ? strings.t("restarted")
        : row.unit.customUnit ? strings.t("customUnit") : "")
      color: row.unit.error || row.unit.restarted ? Commons.Color.urgent : Commons.Color.muted
      font.pixelSize: Commons.Style.font.body
    }
  }
}
