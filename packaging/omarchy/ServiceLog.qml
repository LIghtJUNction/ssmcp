import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import Quickshell.Io
import qs.Commons as Commons
import qs.Ui as Ui
import "Journal.js" as Journal

FocusScope {
  id: root

  required property bool opened
  required property string scope
  required property string unit
  signal backRequested()
  property var lines: []
  property string error: ""

  onOpenedChanged: {
    if (opened) {
      lines = []
      error = ""
    }
  }

  Commons.Translations {
    id: strings
    directory: Qt.resolvedUrl("i18n")
  }

  Process {
    id: journal
    command: ["/usr/bin/journalctl", root.scope === "user" ? "--user-unit" : "--unit", root.unit,
      "--no-pager", "--lines=400", "--follow", "--output=json",
      "--output-fields=MESSAGE,SYSLOG_IDENTIFIER,_COMM,PRIORITY"]
    running: root.opened && root.unit !== ""
    stdout: SplitParser {
      onRead: function(line) {
        const view = viewport.contentItem
        const atEnd = view.atYEnd
        root.lines = Journal.append(root.lines, String(line))
        if (atEnd) Qt.callLater(function() {
          view.contentY = Math.max(0, view.contentHeight - view.height)
        })
      }
    }
    stderr: StdioCollector { id: errors }
    onExited: function(code) {
      if (root.opened && code !== 0)
        root.error = errors.text.trim() || strings.t("journalError").arg(code)
    }
  }

  ColumnLayout {
    anchors.fill: parent
    spacing: Commons.Style.space(10)

    RowLayout {
      Layout.fillWidth: true

      Ui.Button {
        text: strings.t("back")
        focusable: true
        onClicked: root.backRequested()
      }

      Text {
        Layout.fillWidth: true
        text: strings.t("journalTitle").arg(root.unit)
        textFormat: Text.PlainText
        elide: Text.ElideMiddle
        color: Commons.Color.foreground
        font.pixelSize: Commons.Style.font.body
        font.bold: true
      }
    }

    Text {
      Layout.fillWidth: true
      visible: root.error !== "" || root.lines.length === 0
      text: root.error || strings.t("waitingForLogs")
      textFormat: Text.PlainText
      wrapMode: Text.Wrap
      color: root.error ? Commons.Color.urgent : Commons.Color.muted
      font.pixelSize: Commons.Style.font.body
    }

    ScrollView {
      id: viewport
      Layout.fillWidth: true
      Layout.fillHeight: true
      clip: true
      background: Rectangle {
        color: Qt.tint(Commons.Color.background, Qt.alpha(Commons.Color.foreground, 0.06))
        border.color: Qt.alpha(Commons.Color.foreground, 0.2)
        radius: Commons.Style.space(4)
      }

      TextArea {
        text: root.lines.map(row => Qt.formatDateTime(new Date(row.time), "hh:mm:ss")
          + (row.source ? " " + row.source + ": " : " ") + row.message
          + (row.count > 1 ? "  " + strings.t("journalRepeated").arg(row.count) : "")).join("\n")
        readOnly: true
        selectByMouse: true
        textFormat: TextEdit.PlainText
        wrapMode: TextEdit.WrapAnywhere
        font.family: "monospace"
        font.pixelSize: Commons.Style.font.body
        color: Commons.Color.foreground
        padding: Commons.Style.space(9)
        background: null
      }
    }
  }
}
