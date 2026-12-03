import QtQuick
import QtQuick.Layouts
import qs.Commons as Commons
import qs.Ui as Ui

Ui.BarWidget {
  id: root
  moduleName: "io.github.lightjunction.ssmcp"
  property bool editing: false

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
    active: systemUnit.running || userUnit.running
    tooltipText: strings.t("statusTooltip")
      .arg(strings.t("system")).arg(strings.t("state." + (systemUnit.activeState || "unknown")))
      .arg(strings.t("user")).arg(strings.t("state." + (userUnit.activeState || "unknown")))
    onPressed: function(mouseButton) {
      if (mouseButton === Qt.LeftButton || mouseButton === Qt.RightButton) {
        panel.open = !panel.open
        if (panel.open) root.refresh()
      }
    }
  }

  Ui.KeyboardPanel {
    id: panel
    anchorItem: button
    owner: root
    bar: root.bar
    centerOnBar: root.editing
    focusTarget: root.editing ? editor.focusItem : body
    contentWidth: fittedContentWidth(Commons.Style.space(root.editing ? 760 : 425))
    contentHeight: root.editing ? fittedContentHeight(Commons.Style.space(500)) : fittedContentHeight(body.implicitHeight)

    ColumnLayout {
      id: body
      visible: !root.editing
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

    ConfigEditor {
      id: editor
      anchors.fill: parent
      visible: root.editing
      Keys.onEscapePressed: panel.close()
      onBackRequested: root.editing = false
    }
  }

  component ServiceRow: ColumnLayout {
    id: row
    required property Unit unit
    required property Unit other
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
          text: row.unit.loadState === "not-found" ? strings.t("missing")
            : strings.t("state." + (row.unit.activeState || "unknown"), row.unit.activeState)
          color: row.unit.running ? Commons.Color.accent : Commons.Color.foreground
          font.pixelSize: Commons.Style.font.body
        }
      }

      Ui.Button {
        text: strings.t("edit")
        focusable: true
        onClicked: {
          root.editing = true
          editor.openFor(row.unit.scope, row.unit.customUnit)
        }
      }

      Ui.Button {
        text: strings.t(row.unit.running ? "stop" : "start")
        bordered: true
        focusable: true
        enabled: !row.unit.busy && (row.unit.running
          ? row.unit.activeState !== "deactivating"
          : row.unit.loadState === "loaded" && !row.other.running && !row.other.busy)
        opacity: enabled ? 1 : 0.45
        onClicked: row.unit.change(row.unit.running ? "stop" : "start")
      }
    }

    Text {
      Layout.fillWidth: true
      visible: text !== ""
      wrapMode: Text.Wrap
      textFormat: Text.PlainText
      text: row.unit.error || (row.unit.customUnit ? strings.t("customUnit") : "")
      color: row.unit.error ? Commons.Color.urgent : Commons.Color.muted
      font.pixelSize: Commons.Style.font.body
    }
  }
}
