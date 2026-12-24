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
  signal textRequested()
  signal pluginsRequested()
  property string scope: "user"
  property bool customUnit: false
  property var snapshot: ({hosts: [], shared: [], resources: [], unavailable: 0})
  property string target: ""
  property string operation: ""
  property string message: ""
  property string diagnostic: ""
  property var change: null
  property var selected: null
  property var contextEntry: null
  property var editorEntry: null
  property bool creating: false
  property bool creatingLocal: false
  property var localCollapsed: ({})
  property var remoteCollapsed: ({})
  readonly property Item focusItem: creating ? nameField : receiver
  readonly property var host: snapshot.hosts.find(item => item.target === target)
  readonly property var kinds: ["http", "stdio"]
  readonly property var leftRows: treeRows(snapshot.resources, localCollapsed)
  readonly property var rightRows: treeRows(effective(), remoteCollapsed)
  readonly property bool compact: width < Commons.Style.space(600)

  function openFor(newScope, customized) {
    scope = newScope
    customUnit = Boolean(customized)
    target = ""
    selected = null
    creating = false
    remoteCollapsed = ({})
    request("tree")
  }

  function request(action, payload) {
    if (operation) return
    operation = action
    message = ""
    diagnostic = ""
    change = payload
    worker.stdinEnabled = action !== "tree"
    worker.command = Backend.config(scope, action)
    worker.running = true
  }

  function effective() {
    const entries = snapshot.shared.map(row => Object.assign({}, row, {host: null}))
    if (host) for (const row of host.mounts) entries.push(Object.assign({}, row, {host: target}))
    const claimed = Object.create(null)
    return entries.sort((a, b) => a.order - b.order || Number(b.editable) - Number(a.editable)).filter(row => {
      if (claimed[row.path]) return false
      claimed[row.path] = row
      return true
    })
  }

  function treeRows(entries, collapsed) {
    const nodes = Object.create(null)
    const paths = Object.create(null)
    for (const entry of entries) {
      paths[entry.path] = true
      for (let i = entry.path.indexOf("/", 1); i > 0; i = entry.path.indexOf("/", i + 1))
        paths[entry.path.slice(0, i)] = true
      nodes[entry.path] = entry
    }
    const children = Object.create(null)
    for (const path of Object.keys(paths)) {
      if (path === "/") continue
      const parent = parentOf(path)
      if (!children[parent]) children[parent] = []
      children[parent].push(path)
    }
    const rows = []
    function walk(parent, depth) {
      for (const path of (children[parent] || []).sort()) {
        const row = nodes[path] || {path: path, kind: "directory"}
        rows.push(Object.assign({}, row, {name: path.slice(path.lastIndexOf("/") + 1), depth: depth,
          folder: Boolean(children[path]) || row.kind === "directory",
          children: Boolean(children[path])}))
        if (!collapsed[path]) walk(path, depth + 1)
      }
    }
    walk("/", 0)
    return rows
  }

  function parentOf(path) {
    return path.slice(0, path.lastIndexOf("/")) || "/"
  }

  function join(parent, name) {
    return (parent === "/" ? "" : parent) + "/" + name
  }

  function label(item) {
    return (item.alias ? item.alias + "  ·  " : "") + item.address
  }

  function selectLocal(row) {
    if (!row.source && !row.registered) return
    selected = row
    if (creating && !creatingLocal && row.registered)
      sourceField.text = "resource:" + row.path
  }

  function toggleRow(row, local, collapsed) {
    if (!row.children) return
    const state = local ? localCollapsed : remoteCollapsed
    const next = Object.assign({}, state)
    next[row.path] = collapsed === undefined ? !state[row.path] : collapsed
    if (local) localCollapsed = next
    else remoteCollapsed = next
  }

  function rowMenu(row, local) {
    if (local) {
      localContextMenu.directory = row.folder ? row.path : root.parentOf(row.path)
      localContextMenu.popup()
    } else {
      root.contextEntry = row
      contextMenu.popup()
    }
  }

  function createLocalAt(parent) {
    editorEntry = null
    creatingLocal = true
    creating = true
    kindBox.currentIndex = 0
    nameField.text = join(parent, "")
    sourceField.text = ""
    argsField.text = ""
    const expanded = Object.assign({}, localCollapsed)
    delete expanded[parent]
    localCollapsed = expanded
    nameField.forceActiveFocus()
  }

  function createAt(parent) {
    creatingLocal = false
    editorEntry = null
    creating = true
    nameField.text = join(parent, "")
    sourceField.text = selected ? (selected.registered ? "resource:" + selected.path : selected.source || "") : ""
    if (selected) nameField.text += selected.path.split("/").pop()
    argsField.text = ""
    sharedBox.checked = !target
    modeField.text = "0777"
    nameField.forceActiveFocus()
  }

  function editEntry(row) {
    creatingLocal = false
    editorEntry = row
    creating = true
    nameField.text = row.path
    sourceField.text = row.source || ""
    argsField.text = ""
    sharedBox.checked = row.host === null
    modeField.text = row.mode || "0777"
    nameField.forceActiveFocus()
  }

  function mount(path, source, hostName, previous, mode) {
    request("mount", {
      revision: snapshot.revision, host: hostName || null, previous: previous || null,
      path: path, source: source || "", mode: mode || "0777"
    })
  }

  function dropAt(parent) {
    if (!root.selected || root.operation || root.snapshot.revision === undefined) return
    const source = root.selected
    const path = join(parent, source.path.split("/").pop())
    if (effective().some(row => row.path === path)) {
      message = strings.t("mountExists").arg(path)
      return
    }
    mount(path, source.registered ? "resource:" + source.path : source.source, target)
  }

  Commons.Translations {
    id: strings
    directory: Qt.resolvedUrl("i18n")
  }

  Process {
    id: worker
    stdout: StdioCollector { id: output }
    stderr: StdioCollector { id: errors }
    onStarted: if (root.operation !== "tree") write(JSON.stringify(root.change) + "\n")
    onExited: function(code) {
      const action = root.operation
      root.operation = ""
      if (code !== 0) {
        root.message = strings.t("editorError").arg(code)
        root.diagnostic = errors.text.trim()
        return
      }
      try {
        root.snapshot = JSON.parse(output.text)
        if (!root.target) root.target = root.snapshot.primary || (root.snapshot.hosts[0]?.target ?? "")
        if (action !== "tree") {
          root.creating = false
          root.message = strings.t(action === "resource" ? "localResourceSaved" : "saved")
        }
      } catch (_) {
        root.message = strings.t("editorUnavailable")
      }
    }
    onRunningChanged: if (!running && root.operation) Qt.callLater(function() {
      if (!running && root.operation) {
        root.operation = ""
        root.message = strings.t("editorUnavailable")
      }
    })
  }

  Menu {
    id: localContextMenu
    property string directory: "/"
    MenuItem {
      text: strings.t("localResourceNew")
      enabled: !root.operation && root.snapshot.revision !== undefined
      onTriggered: root.createLocalAt(localContextMenu.directory)
    }
  }

  Menu {
    id: contextMenu
    objectName: "mountContext"
    MenuItem {
      text: strings.t("mountNew")
      onTriggered: root.createAt(root.contextEntry.folder ? root.contextEntry.path
        : root.parentOf(root.contextEntry.path))
    }
    MenuItem {
      text: strings.t("mountRename")
      enabled: root.contextEntry?.editable ?? false
      onTriggered: root.editEntry(root.contextEntry)
    }
    MenuItem {
      text: strings.t("mountRemove")
      enabled: root.contextEntry?.editable ?? false
      onTriggered: {
        removeDialog.path = root.contextEntry.path
        removeDialog.entry = root.contextEntry
        removeDialog.open()
      }
    }
  }

  Dialog {
    id: removeDialog
    property string path: ""
    property var entry: null
    title: strings.t("mountRemovePrompt").arg(path)
    modal: true
    anchors.centerIn: parent
    footer: DialogButtonBox {
      Button {
        text: strings.t("mountCancel")
        DialogButtonBox.buttonRole: DialogButtonBox.RejectRole
      }
      Button {
        text: strings.t("mountRemove")
        DialogButtonBox.buttonRole: DialogButtonBox.AcceptRole
      }
    }
    onAccepted: root.mount(null, null, entry.host, entry.key)
  }

  FolderDialog {
    id: folderPicker
    title: strings.t("mountChooseNativeFolder")
    acceptLabel: strings.t("mountChoose")
    rejectLabel: strings.t("mountCancel")
    onAccepted: sourceField.text = localPath(selectedFolder)
  }

  FileDialog {
    id: programPicker
    title: strings.t(root.creatingLocal ? "mountChooseProgram" : "mountChooseFile")
    acceptLabel: strings.t("mountChoose")
    rejectLabel: strings.t("mountCancel")
    onAccepted: sourceField.text = localPath(selectedFile)
  }

  function localPath(url) {
    return decodeURIComponent(String(url).replace(/^file:\/\//, ""))
  }

  ColumnLayout {
    anchors.fill: parent
    spacing: Commons.Style.space(8)

    RowLayout {
      Layout.fillWidth: true
      spacing: Commons.Style.space(4)
      Ui.Button {
        text: "‹"
        tooltipText: strings.t("back")
        Accessible.name: strings.t("back")
        focusable: true
        onClicked: root.backRequested()
      }
      Text {
        text: strings.t("mountTree")
        Layout.fillWidth: true
        color: Commons.Color.foreground
        font.bold: true
        font.pixelSize: Commons.Style.font.body * 1.15
        elide: Text.ElideRight
      }
      ToolbarButton {
        text: root.compact ? "↻" : strings.t("reload")
        tooltipText: strings.t("reload")
        Accessible.name: tooltipText
        enabled: !root.operation
        onClicked: root.request("tree")
      }
      ToolbarButton {
        text: root.compact ? "󰐱" : strings.t("pluginManager")
        tooltipText: strings.t("pluginManager")
        Accessible.name: tooltipText
        enabled: !root.operation
        onClicked: root.pluginsRequested()
      }
      ToolbarButton {
        text: root.compact ? "TOML" : strings.t("mountTextEditor")
        tooltipText: strings.t("mountTextEditor")
        Accessible.name: tooltipText
        enabled: !root.operation
        onClicked: root.textRequested()
      }
    }

    Text {
      Layout.fillWidth: true
      visible: root.customUnit
      text: strings.t("customUnit")
      color: Commons.Color.muted
      wrapMode: Text.WordWrap
      font.pixelSize: Commons.Style.font.bodySmall
    }

    RowLayout {
      Layout.fillWidth: true
      spacing: Commons.Style.space(10)
      Text {
        text: strings.t("mountReceiver")
        color: Commons.Color.muted
        font.pixelSize: Commons.Style.font.bodySmall
      }
      TreeCombo {
        id: receiver
        Layout.fillWidth: true
        editable: true
        Accessible.name: strings.t("mountReceiver")
        model: root.snapshot.hosts.map(host => ({name: root.label(host), target: host.target}))
        textRole: "name"
        valueRole: "target"
        currentIndex: root.snapshot.hosts.findIndex(host => host.target === root.target)
        onActivated: root.target = currentValue
        onAccepted: {
          const found = root.snapshot.hosts.find(host => root.label(host) === editText || host.alias === editText)
          if (found || /^[^\s@]+@[^\s@]+$/.test(editText.trim())) root.target = found ? found.target : editText.trim()
          else root.message = strings.t("targetHint")
        }
      }
    }

    Rectangle {
      Layout.fillWidth: true
      Layout.preferredHeight: 1
      color: Qt.alpha(Commons.Color.foreground, 0.13)
    }

    RowLayout {
      Layout.fillWidth: true
      Layout.fillHeight: true
      spacing: Commons.Style.space(13)

      TreePane {
        Layout.fillWidth: true
        Layout.fillHeight: true
        Layout.preferredWidth: 1
        title: strings.t("mountLocal")
        emptyText: strings.t("mountNoSources")
        model: root.leftRows
        local: true
        actionText: strings.t("localResourceAdd")
        onAction: root.createLocalAt("/")
      }
      Rectangle {
        Layout.fillHeight: true
        Layout.preferredWidth: 1
        color: Qt.alpha(Commons.Color.foreground, 0.13)
      }
      TreePane {
        Layout.fillWidth: true
        Layout.fillHeight: true
        Layout.preferredWidth: 1
        title: strings.t("mountRemote")
        actionText: strings.t("mountNew")
        onAction: root.createAt("/")
        model: [Object.assign({kind: "directory"}, root.effective().find(row => row.path === "/") || {}, {
          path: "/", name: "/",
          depth: 0, folder: true, children: root.rightRows.length > 0
        })].concat(root.remoteCollapsed["/"] ? [] :
          root.rightRows.map(row => Object.assign({}, row, {depth: row.depth + 1})))
      }
    }

    ColumnLayout {
      Layout.fillWidth: true
      visible: root.creating
      RowLayout {
        Layout.fillWidth: true
        TreeCombo {
          id: kindBox
          visible: root.creatingLocal
          model: root.kinds.map(kind => strings.t("mountKind." + kind))
        }
        TreeField {
          id: nameField
          Layout.fillWidth: true
          placeholderText: root.creatingLocal ? "/local/notes" : "/notes"
          selectByMouse: true
        }
        CheckBox {
          id: sharedBox
          visible: !root.creatingLocal
          text: strings.t("mountShared")
          enabled: !root.editorEntry && !!root.target
        }
        TreeField {
          id: modeField
          visible: !root.creatingLocal
          Layout.preferredWidth: Commons.Style.space(90)
          placeholderText: strings.t("mountMode")
          text: "0777"
          validator: RegularExpressionValidator { regularExpression: /0?[0-7]{3}/ }
        }
      }
      RowLayout {
        Layout.fillWidth: true
        TreeField {
          id: sourceField
          Layout.fillWidth: true
          selectByMouse: true
          placeholderText: strings.t(root.creatingLocal ? "mountSource." + root.kinds[kindBox.currentIndex] : "mountSource")
        }
        Ui.Button {
          text: strings.t("mountBrowse")
          focusable: true
          visible: !root.creatingLocal || root.kinds[kindBox.currentIndex] === "stdio"
          onClicked: programPicker.open()
        }
        Ui.Button {
          text: strings.t("mountKind.directory")
          visible: !root.creatingLocal
          focusable: true
          onClicked: folderPicker.open()
        }
      }
      TextArea {
        id: argsField
        Layout.fillWidth: true
        Layout.preferredHeight: Commons.Style.space(55)
        visible: root.creatingLocal && root.kinds[kindBox.currentIndex] === "stdio"
        placeholderText: strings.t("mountArgs")
      }
      RowLayout {
        Layout.fillWidth: true
        Item { Layout.fillWidth: true }
        Ui.Button { text: strings.t("mountCancel"); focusable: true; onClicked: root.creating = false }
        Ui.Button {
          text: root.editorEntry ? strings.t("save") : strings.t(root.creatingLocal ? "localResourceNew" : "mountNew")
          focusable: true
          enabled: !root.operation && nameField.text.startsWith("/")
          onClicked: {
            const path = nameField.text.trim().replace(/\/$/, "") || "/"
            if (root.creatingLocal) {
              root.request("resource", {revision: root.snapshot.revision, path: path,
                transport: root.kinds[kindBox.currentIndex], source: sourceField.text.trim(),
                args: argsField.text === "" ? [] : argsField.text.split("\n")})
              return
            }
            const previous = root.editorEntry?.key
            const current = root.effective().find(row => row.path === path)
            if (current && (!previous || current.key !== previous || current.host !== root.editorEntry.host)) {
              root.message = strings.t("mountExists").arg(path)
              return
            }
            root.mount(path, sourceField.text.trim(),
              sharedBox.checked ? null : root.target, previous, modeField.text.trim())
          }
        }
      }
    }

    Text {
      Layout.fillWidth: true
      text: root.operation === "tree" ? strings.t("loading")
        : root.operation ? strings.t("saving")
        : root.message || (root.snapshot.unavailable ? strings.t("mountImportsUnavailable").arg(root.snapshot.unavailable) : "")
      visible: text !== ""
      elide: Text.ElideRight
      color: Commons.Color.muted
      font.pixelSize: Commons.Style.font.body
      ToolTip.visible: diagnosticHover.hovered && root.diagnostic !== ""
      ToolTip.text: root.diagnostic
      HoverHandler { id: diagnosticHover }
    }
  }

  component ToolbarButton: Ui.Button {
    focusable: true
    horizontalPadding: Commons.Style.space(8)
    verticalPadding: Commons.Style.space(6)
    fontSize: Commons.Style.font.bodySmall
  }

  component TreeCombo: ComboBox {
    palette.base: Commons.Color.background
    palette.text: Commons.Color.foreground
    palette.window: Commons.Color.background
    palette.windowText: Commons.Color.foreground
    palette.button: Commons.Color.background
    palette.buttonText: Commons.Color.foreground
    palette.highlight: Commons.Color.accent
    palette.highlightedText: Commons.Color.background
    background: Rectangle {
      implicitHeight: Commons.Style.space(36)
      radius: Commons.Style.space(7)
      color: Qt.alpha(Commons.Color.foreground, 0.06)
      border.width: parent.activeFocus ? 1 : 0
      border.color: Commons.Color.accent
    }
  }

  component TreeField: TextField {
    palette.base: Commons.Color.background
    palette.text: Commons.Color.foreground
    palette.placeholderText: Commons.Color.muted
    palette.highlight: Commons.Color.accent
    palette.highlightedText: Commons.Color.background
  }

  component TreePane: ColumnLayout {
    id: pane
    property string title: ""
    property string emptyText: ""
    property var model: []
    property bool local: false
    property string actionText: ""
    signal action()
    spacing: Commons.Style.space(5)

    RowLayout {
      Layout.fillWidth: true
      Text {
        Layout.fillWidth: true
        text: pane.title
        color: Commons.Color.foreground
        font.bold: true
        font.pixelSize: Commons.Style.font.body
        elide: Text.ElideRight
      }
      ToolbarButton {
        text: root.compact ? "+" : "+ " + pane.actionText
        tooltipText: pane.actionText
        Accessible.name: pane.actionText
        foreground: Commons.Color.accent
        enabled: !root.operation && root.snapshot.revision !== undefined
        visible: pane.actionText !== ""
        onClicked: pane.action()
      }
    }

    Item {
      Layout.fillWidth: true
      Layout.fillHeight: true

      Text {
        anchors.centerIn: parent
        visible: pane.model.length === 0
        text: pane.emptyText
        color: Commons.Color.muted
      }

      MouseArea {
        anchors.fill: parent
        acceptedButtons: Qt.RightButton
        enabled: pane.local
        onClicked: {
          localContextMenu.directory = "/"
          localContextMenu.popup()
        }
      }

      ListView {
        id: list
        acceptedButtons: Qt.LeftButton
        anchors.fill: parent
        clip: true
        model: pane.model
        activeFocusOnTab: true
        keyNavigationEnabled: true
        Accessible.role: Accessible.Tree
        Accessible.name: pane.title
        ScrollBar.vertical: ScrollBar {}
        Keys.onLeftPressed: {
          if (currentItem) root.toggleRow(currentItem.modelData,pane.local,true)
        }
        Keys.onRightPressed: {
          if (currentItem) root.toggleRow(currentItem.modelData,pane.local,false)
        }
        Keys.onReturnPressed: {
          if (!currentItem) return
          const entry = currentItem.modelData
          if (pane.local) root.selectLocal(entry)
          else if (entry.editable && !root.operation) { root.editEntry(entry); return }
          root.toggleRow(entry,pane.local)
        }
        Keys.onPressed: function(event) {
          if (!currentItem) return
          if (event.key === Qt.Key_Menu || (event.key === Qt.Key_F10 && (event.modifiers & Qt.ShiftModifier))) {
            root.rowMenu(currentItem.modelData,pane.local)
            event.accepted = true
          }
        }

        delegate: Item {
          id: row
          required property var modelData
          required property int index
          objectName: (pane.local ? "local:" : "remote:") + modelData.path
          width: ListView.view.width
          height: Commons.Style.space(32)
          readonly property bool highlighted: mouse.containsMouse || drop.containsDrag
            || (pane.local && root.selected?.path === modelData.path)
          readonly property bool keyboardFocus: list.activeFocus && row.ListView.isCurrentItem
          readonly property string kindLabel: row.modelData.transport
            || (row.modelData.source && row.modelData.source.startsWith("resource:") ? "resource" : row.modelData.kind)
            || (row.modelData.source ? "unknown" : "")
          Accessible.role: Accessible.TreeItem
          Accessible.name: row.modelData.name
          Accessible.description: row.modelData.path + (row.kindLabel ? " · " + strings.t("mountKind." + row.kindLabel) : "")
            + (row.modelData.mode ? " · " + row.modelData.mode : "")
          Accessible.selected: row.keyboardFocus || (pane.local && root.selected?.path === modelData.path)
          Accessible.onPressAction: {
            if (pane.local) root.selectLocal(row.modelData)
            else if (row.modelData.editable && !root.operation) { root.editEntry(row.modelData); return }
            root.toggleRow(row.modelData,pane.local)
          }

          Rectangle {
            anchors.fill: parent
            radius: Commons.Style.space(4)
            color: row.highlighted || row.keyboardFocus ? Qt.alpha(Commons.Color.accent, 0.12) : "transparent"
            border.width: row.keyboardFocus ? 1 : 0
            border.color: Commons.Color.accent
          }

          RowLayout {
            anchors.fill: parent
            anchors.leftMargin: Commons.Style.space(6 + row.modelData.depth * 14)
            anchors.rightMargin: Commons.Style.space(6)
            spacing: Commons.Style.space(5)
            Text {
              text: row.modelData.children
                ? ((pane.local ? root.localCollapsed : root.remoteCollapsed)[row.modelData.path] ? "▸" : "▾")
                : " "
              color: Commons.Color.muted
              font.pixelSize: Commons.Style.font.body
              horizontalAlignment: Text.AlignHCenter
              Layout.preferredWidth: Commons.Style.space(12)
            }
            Text {
              text: row.modelData.transport || row.kindLabel === "resource" ? "󰘦"
                : row.modelData.folder ? "󰉋" : "󰈔"
              color: row.modelData.folder ? Commons.Color.accent : Commons.Color.muted
              font.family: Commons.Style.font.family
              font.pixelSize: Commons.Style.font.icon
              Layout.preferredWidth: Commons.Style.space(20)
              horizontalAlignment: Text.AlignHCenter
            }
            Text {
              Layout.fillWidth: true
              text: row.modelData.name
              color: Commons.Color.foreground
              elide: Text.ElideMiddle
              textFormat: Text.PlainText
              font.pixelSize: Commons.Style.font.body
            }
            Text {
              visible: !pane.local && Boolean(row.modelData.mode)
              text: row.modelData.mode || ""
              color: Commons.Color.muted
              font.pixelSize: Commons.Style.font.bodySmall
            }
            Text {
              visible: !root.compact && row.kindLabel !== "" && Boolean(row.modelData.source || row.modelData.transport || row.modelData.mode)
              text: row.kindLabel ? strings.t("mountKind." + row.kindLabel) : ""
              color: Commons.Color.muted
              font.pixelSize: Commons.Style.font.bodySmall
            }
          }

          ToolTip.visible: mouse.containsMouse && Boolean(row.modelData.source)
          ToolTip.text: row.modelData.source || ""

          Item {
            id: ghost
            Drag.active: mouse.drag.active && pane.local && Boolean(row.modelData.source)
            Drag.keys: ["ssmcp-resource"]
            Drag.supportedActions: Qt.CopyAction
            Drag.proposedAction: Qt.CopyAction
          }

          MouseArea {
            id: mouse
            anchors.fill: parent
            hoverEnabled: true
            acceptedButtons: Qt.LeftButton | Qt.RightButton
            drag.target: pane.local && Boolean(row.modelData.source) ? ghost : null
            onPressed: function(event) {
              if (pane.local && (row.modelData.source || row.modelData.registered) && event.button === Qt.LeftButton) {
                root.selectLocal(row.modelData)
                ghost.x = event.x
                ghost.y = event.y
              }
            }
            onReleased: if (ghost.Drag.active) ghost.Drag.drop()
            onClicked: function(event) {
              list.currentIndex = row.index
              list.forceActiveFocus()
              if (event.button === Qt.RightButton) root.rowMenu(row.modelData,pane.local)
              else root.toggleRow(row.modelData,pane.local)
            }
            onDoubleClicked: {
              if (!pane.local && row.modelData.editable) root.editEntry(row.modelData)
            }
          }

          DropArea {
            id: drop
            anchors.fill: parent
            enabled: !pane.local && row.modelData.folder && !root.operation
            keys: ["ssmcp-resource"]
            onDropped: function(event) {
              root.dropAt(row.modelData.path)
              event.acceptProposedAction()
            }
          }
        }
      }
    }
  }
}
