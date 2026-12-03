import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import Quickshell
import Quickshell.Io
import qs.Commons as Commons
import qs.Ui as Ui
import "ConfigSyntax.js" as Syntax

FocusScope {
  id: root
  signal backRequested()
  readonly property alias focusItem: input

  property string scope: "user"
  property bool customUnit: false
  property var original: null
  property string originalEditorText: ""
  property bool loaded: false
  property string operation: ""
  property string message: ""
  property bool failed: false
  property string pendingContents: ""
  property bool pendingClose: false
  readonly property bool dirty: loaded && input.text !== originalEditorText
  readonly property string configHome: Quickshell.env("XDG_CONFIG_HOME") || Quickshell.env("HOME") + "/.config"
  readonly property string path: scope === "system" ? "/etc/ssmcp/config.toml" : configHome + "/ssmcp/config.toml"
  readonly property string environmentPath: scope === "system"
    ? "/etc/ssmcp/ssmcp.env" : configHome + "/ssmcp/ssmcp.env"
  readonly property var suggestions: loaded && !operation && !input.inputMethodComposing
    && input.selectedText === "" ? Syntax.complete(input.text, input.cursorPosition) : []

  function openFor(newScope, customized) {
    scope = newScope
    customUnit = customized
    request("read")
  }

  function request(action) {
    if (operation) return
    operation = action
    failed = false
    message = ""
    if (action === "read") {
      loaded = false
      input.clear()
    } else {
      pendingContents = input.text
    }
    const command = ["/usr/bin/ssmcp", "config", action]
    editorProcess.stdinEnabled = action === "save"
    editorProcess.command = scope === "system"
      ? ["/usr/bin/pkexec"].concat(command, ["--system"]) : command
    editorProcess.running = true
  }

  function accept(suggestion) {
    if (!suggestion) return
    input.remove(suggestion.from, suggestion.to)
    input.insert(suggestion.from, suggestion.value)
    input.cursorPosition = suggestion.from + suggestion.value.length
    input.forceActiveFocus()
  }

  function back() {
    if (operation) return
    if (dirty) pendingClose = true
    else backRequested()
  }

  Commons.Translations {
    id: strings
    directory: Qt.resolvedUrl("i18n")
  }

  Process {
    id: editorProcess
    stdout: StdioCollector { id: output }
    stderr: StdioCollector { id: errors }

    onStarted: {
      if (root.operation === "save")
        write(JSON.stringify({original: root.original, contents: root.pendingContents}) + "\n")
    }

    onExited: function(code) {
      if (!root.operation) return
      const action = root.operation
      root.operation = ""
      if (code !== 0) {
        root.failed = true
        root.message = errors.text.trim() || strings.t("editorError").arg(code)
        return
      }
      if (action === "read") {
        try {
          root.original = JSON.parse(output.text)
        } catch (error) {
          root.failed = true
          root.message = strings.t("editorError").arg(code)
          return
        }
        input.text = root.original === null ? "" : root.original
        root.originalEditorText = input.text
        input.cursorPosition = 0
        root.loaded = true
        input.forceActiveFocus()
      } else {
        root.original = root.pendingContents
        root.originalEditorText = root.pendingContents
        root.pendingContents = ""
        root.message = strings.t("saved")
      }
    }

    onRunningChanged: {
      if (!running && root.operation) Qt.callLater(function() {
        if (!running && root.operation) {
          root.operation = ""
          root.failed = true
          root.message = strings.t("editorUnavailable")
        }
      })
    }
  }

  Shortcut {
    sequences: [StandardKey.Save]
    enabled: root.visible && root.dirty && !root.operation
    onActivated: root.request("save")
  }

  ColumnLayout {
    anchors.fill: parent
    spacing: Commons.Style.space(10)

    RowLayout {
      Layout.fillWidth: true

      Ui.Button {
        text: strings.t("back")
        focusable: true
        enabled: !root.operation
        onClicked: root.back()
      }

      Text {
        Layout.fillWidth: true
        text: strings.t("editorTitle").arg(strings.t(scope))
        elide: Text.ElideRight
        color: Commons.Color.foreground
        font.bold: true
        font.pixelSize: Commons.Style.font.body
      }
    }

    Text {
      Layout.fillWidth: true
      text: root.path
      color: Commons.Color.foreground
      elide: Text.ElideMiddle
      font.family: "monospace"
      font.pixelSize: Commons.Style.font.body
    }

    Text {
      Layout.fillWidth: true
      text: strings.t("editorEnvPath").arg(root.environmentPath)
      textFormat: Text.PlainText
      elide: Text.ElideMiddle
      color: Commons.Color.muted
      font.pixelSize: Commons.Style.font.body
    }

    Text {
      Layout.fillWidth: true
      visible: text !== ""
      text: root.customUnit ? strings.t("customUnit") : ""
      color: Commons.Color.muted
      wrapMode: Text.WordWrap
      font.pixelSize: Commons.Style.font.body
    }

    ScrollView {
      id: viewport
      Layout.fillHeight: true
      Layout.fillWidth: true
      clip: true
      background: Rectangle {
        color: Qt.tint(Commons.Color.background, Qt.alpha(Commons.Color.foreground, 0.05))
        border.color: Qt.alpha(Commons.Color.foreground, 0.2)
        radius: Commons.Style.space(4)
      }

      TextArea {
        id: input
        property bool highlighted: !inputMethodComposing && selectedText === "" && !text.includes("\t")
        readOnly: !root.loaded || root.operation !== ""
        textFormat: TextEdit.PlainText
        wrapMode: TextEdit.NoWrap
        selectByMouse: true
        color: highlighted ? "transparent" : Commons.Color.foreground
        selectionColor: Commons.Color.accent
        selectedTextColor: Commons.Color.background
        font.family: "monospace"
        font.pixelSize: Commons.Style.font.body + 1
        padding: Commons.Style.space(9)
        background: null

        cursorDelegate: Rectangle {
          width: 1
          color: Commons.Color.foreground
        }

        Keys.onTabPressed: function(event) {
          if (root.suggestions.length > 0) root.accept(root.suggestions[0])
          else event.accepted = false
        }

        Repeater {
          model: input.highlighted ? Syntax.lines(input.text) : []
          Text {
            required property var modelData
            readonly property rect position: input.positionToRectangle(modelData.offset)
            x: position.x
            y: position.y
            textFormat: Text.StyledText
            text: Syntax.highlight(modelData.line, {
              section: String(Commons.Color.accent),
              comment: String(Commons.Color.muted),
              string: String(Qt.tint(Commons.Color.foreground, Qt.alpha(Commons.Color.accent, 0.65))),
              value: String(Qt.tint(Commons.Color.foreground, Qt.alpha(Commons.Color.urgent, 0.65)))
            })
            color: Commons.Color.foreground
            font: input.font
          }
        }
      }
    }

    Flow {
      Layout.fillWidth: true
      spacing: Commons.Style.space(5)
      visible: root.suggestions.length > 0 && !root.pendingClose
      Ui.Button {
        text: strings.t("complete")
        focusable: true
        onClicked: root.accept(root.suggestions[0])
      }
      Repeater {
        model: root.suggestions
        Ui.Button {
          required property var modelData
          text: modelData.value
          focusable: true
          onClicked: root.accept(modelData)
        }
      }
    }

    Text {
      Layout.fillWidth: true
      wrapMode: Text.Wrap
      textFormat: Text.PlainText
      visible: text !== ""
      text: root.pendingClose ? strings.t("discardQuestion")
        : root.operation ? strings.t(root.operation === "save" ? "saving" : "loading")
        : root.message
      color: root.failed ? Commons.Color.urgent : Commons.Color.foreground
      font.pixelSize: Commons.Style.font.body
    }

    RowLayout {
      Layout.fillWidth: true

      Ui.Button {
        visible: root.loaded && !root.operation && !root.pendingClose && !Syntax.hasGuide(input.text)
        text: strings.t("example")
        focusable: true
        onClicked: {
          input.insert(0, input.text.trim() ? Syntax.resourceGuide(strings) + "\n"
            : Syntax.example(strings, root.scope))
          input.cursorPosition = 0
          input.forceActiveFocus()
        }
      }

      Item { Layout.fillWidth: true }

      Ui.Button {
        text: strings.t(root.pendingClose ? "cancel" : "reload")
        focusable: true
        enabled: !root.operation && (!root.dirty || root.pendingClose)
        onClicked: {
          if (root.pendingClose) root.pendingClose = false
          else root.request("read")
        }
      }

      Ui.Button {
        visible: root.pendingClose
        text: strings.t("discard")
        focusable: true
        onClicked: {
          root.pendingClose = false
          input.text = root.originalEditorText
          root.backRequested()
        }
      }

      Ui.Button {
        visible: !root.pendingClose
        text: strings.t("save")
        bordered: true
        focusable: true
        enabled: root.dirty && !root.operation
        opacity: enabled ? 1 : 0.45
        onClicked: root.request("save")
      }
    }
  }
}
