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
  readonly property var kinds: creatingLocal ? ["http", "stdio", "cli", "skill", "skills", "file", "directory"]
    : ["resource", "http", "stdio", "cli", "skill", "skills", "folder", "file", "directory"]
  readonly property var leftRows: treeRows(snapshot.resources, localCollapsed)
  readonly property var rightRows: treeRows(effective(), remoteCollapsed)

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
      if (!row.editable && row.kind === "skill") {
        const parent = claimed[row.key.replace(/\/$/, "")]
        if (!parent || parent.order !== row.order || parent.host !== row.host) return false
      }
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
        const row = nodes[path] || {path: path, kind: "folder"}
        rows.push(Object.assign({}, row, {name: path.slice(path.lastIndexOf("/") + 1), depth: depth,
          folder: Boolean(children[path]) || ["folder", "skills"].includes(row.kind),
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
    return (item.alias ? "/" + item.alias + "/  →  " : "") + "/" + item.address + "/"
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

  function createAt(parent, kind) {
    creatingLocal = false
    editorEntry = null
    creating = true
    kindBox.currentIndex = kinds.indexOf(kind)
    nameField.text = join(parent, kind === "skill" ? "$" : kind === "skills" ? "$$" : "")
    sourceField.text = kind === "resource" && selected ? selected.path : ""
    if (sourceField.text) nameField.text += sourceField.text.split("/").pop()
    argsField.text = ""
    sharedBox.checked = !target
    readOnlyBox.checked = false
    nameField.forceActiveFocus()
  }

  function editEntry(row) {
    creatingLocal = false
    editorEntry = row
    creating = true
    const kind = row.source.startsWith("resource:") || ["http", "stdio", "resource"].includes(row.kind) ? "resource" : row.kind
    kindBox.currentIndex = kinds.indexOf(kind)
    nameField.text = row.path
    sourceField.text = kind === "resource" ? row.source.replace(/^resource:/, "")
      : kind === "cli" ? row.source.slice(1) : row.source.replace(/^(file|dir):/, "")
    argsField.text = ""
    sharedBox.checked = row.host === null
    readOnlyBox.checked = Boolean(row.read_only)
    nameField.forceActiveFocus()
  }

  function mount(path, kind, source, hostName, previous, args, readOnly) {
    request("mount", {
      revision: snapshot.revision, host: hostName || null, previous: previous || null,
      path: path, kind: kind, source: source, args: args || [], read_only: Boolean(readOnly)
    })
  }

  function dropAt(parent) {
    if (!root.selected || root.operation || root.snapshot.revision === undefined) return
    const source = root.selected
    const kind = ["cli", "skill", "skills", "file", "directory"].includes(source.kind) ? source.kind : "resource"
    const prefix = kind === "skill" ? "$" : kind === "skills" ? "$$" : ""
    const name = source.path.split("/").pop().replace(/^\$+/, "")
    const path = join(parent, prefix + name)
    if (effective().some(row => row.path === path)) {
      message = strings.t("mountExists").arg(path)
      return
    }
    mount(path, source.registered ? "resource" : kind,
      source.registered || kind === "resource" ? source.path : source.source, target)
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
        : root.parentOf(root.contextEntry.path), "resource")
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
    onAccepted: root.mount(null, null, null, entry.host, entry.key)
  }

  FolderDialog {
    id: folderPicker
    title: strings.t(root.kinds[kindBox.currentIndex] === "directory" ? "mountChooseNativeFolder" : "mountChooseFolder")
    acceptLabel: strings.t("mountChoose")
    rejectLabel: strings.t("mountCancel")
    onAccepted: sourceField.text = localPath(selectedFolder)
  }

  FileDialog {
    id: programPicker
    title: strings.t(root.kinds[kindBox.currentIndex] === "file" ? "mountChooseFile" : "mountChooseProgram")
    acceptLabel: strings.t("mountChoose")
    rejectLabel: strings.t("mountCancel")
    onAccepted: sourceField.text = localPath(selectedFile)
  }

  function localPath(url) {
    return decodeURIComponent(String(url).replace(/^file:\/\//, ""))
  }

  ColumnLayout {
    anchors.fill: parent
    spacing: Commons.Style.space(10)

    RowLayout {
      Layout.fillWidth: true
      Ui.Button { text: strings.t("back"); focusable: true; onClicked: root.backRequested() }
      Text {
        text: strings.t("mountTree")
        Layout.fillWidth: true
        color: Commons.Color.foreground
        font.bold: true
        font.pixelSize: Commons.Style.font.body
      }
      Ui.Button { text: strings.t("reload"); focusable: true; enabled: !root.operation; onClicked: root.request("tree") }
      Ui.Button { text: strings.t("mountTextEditor"); focusable: true; enabled: !root.operation; onClicked: root.textRequested() }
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
      TreeCombo {
        id: receiver
        Layout.fillWidth: true
        editable: true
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
      Ui.Button {
        text: strings.t("mountNew")
        focusable: true
        enabled: !root.operation && root.snapshot.revision !== undefined
        onClicked: root.createAt("/", "resource")
      }
    }

    RowLayout {
      Layout.fillWidth: true
      Layout.fillHeight: true
      spacing: Commons.Style.space(10)

      TreePane {
        Layout.fillWidth: true
        Layout.fillHeight: true
        Layout.preferredWidth: 1
        title: strings.t("mountLocal")
        emptyText: strings.t("mountNoSources")
        model: root.leftRows
        local: true
      }

      TreePane {
        Layout.fillWidth: true
        Layout.fillHeight: true
        Layout.preferredWidth: 1
        title: strings.t("mountRemote")
        model: [Object.assign({kind: "folder"}, root.effective().find(row => row.path === "/") || {}, {
          path: "/", name: root.host ? "/" + root.host.address + "/"
            : root.target ? "/" + root.target.split("@")[1] + ":443/" : strings.t("mountShared"),
          depth: 0, folder: true, children: root.rightRows.length > 0
        })].concat(root.rightRows.map(row => Object.assign({}, row, {depth: row.depth + 1})))
      }
    }

    ColumnLayout {
      Layout.fillWidth: true
      visible: root.creating
      RowLayout {
        Layout.fillWidth: true
        TreeCombo {
          id: kindBox
          model: root.kinds.map(kind => strings.t("mountKind." + kind))
          onActivated: {
            if (root.creatingLocal) return
            const kind = root.kinds[currentIndex]
            const prefix = kind === "skill" ? "$" : kind === "skills" ? "$$" : ""
            const name = nameField.text.split("/").pop().replace(/^\$+/, "")
            nameField.text = root.join(root.parentOf(nameField.text), prefix + name)
          }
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
        CheckBox {
          id: readOnlyBox
          visible: !root.creatingLocal
          text: strings.t("mountReadOnly")
        }
      }
      RowLayout {
        Layout.fillWidth: true
        visible: root.kinds[kindBox.currentIndex] !== "folder"
        TreeField {
          id: sourceField
          Layout.fillWidth: true
          selectByMouse: true
          placeholderText: strings.t("mountSource." + (root.kinds[kindBox.currentIndex] || "resource"))
        }
        Ui.Button {
          text: strings.t("mountBrowse")
          focusable: true
          visible: ["cli", "stdio", "skill", "skills", "file", "directory"].includes(root.kinds[kindBox.currentIndex])
          onClicked: {
            if (["skill", "skills", "directory"].includes(root.kinds[kindBox.currentIndex])) folderPicker.open()
            else programPicker.open()
          }
        }
      }
      TextArea {
        id: argsField
        Layout.fillWidth: true
        Layout.preferredHeight: Commons.Style.space(55)
        visible: root.kinds[kindBox.currentIndex] === "stdio"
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
                kind: root.kinds[kindBox.currentIndex], source: sourceField.text.trim(),
                args: argsField.text === "" ? [] : argsField.text.split("\n")})
              return
            }
            const previous = root.editorEntry?.key
            const current = root.effective().find(row => row.path === path)
            if (current && (!previous || current.key !== previous || current.host !== root.editorEntry.host)) {
              root.message = strings.t("mountExists").arg(path)
              return
            }
            root.mount(path, root.kinds[kindBox.currentIndex], sourceField.text.trim(),
              sharedBox.checked ? null : root.target, previous,
              argsField.text === "" ? [] : argsField.text.split("\n"), readOnlyBox.checked)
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

  component TreeCombo: ComboBox {
    palette.base: Commons.Color.background
    palette.text: Commons.Color.foreground
    palette.window: Commons.Color.background
    palette.windowText: Commons.Color.foreground
    palette.button: Commons.Color.background
    palette.buttonText: Commons.Color.foreground
    palette.highlight: Commons.Color.accent
    palette.highlightedText: Commons.Color.background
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

    Text {
      text: pane.title
      color: Commons.Color.foreground
      font.bold: true
      font.pixelSize: Commons.Style.font.body
    }

    Rectangle {
      Layout.fillWidth: true
      Layout.fillHeight: true
      color: Qt.tint(Commons.Color.background, Qt.alpha(Commons.Color.foreground, 0.04))
      border.color: Qt.alpha(Commons.Color.foreground, 0.18)
      radius: Commons.Style.space(5)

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
        acceptedButtons: Qt.LeftButton
        anchors.fill: parent
        anchors.margins: Commons.Style.space(4)
        clip: true
        model: pane.model
        ScrollBar.vertical: ScrollBar {}

        delegate: Item {
          id: row
          required property var modelData
          objectName: (pane.local ? "local:" : "remote:") + modelData.path
          width: ListView.view.width
          height: Commons.Style.space(29)
          readonly property bool highlighted: mouse.containsMouse || drop.containsDrag
            || (pane.local && root.selected?.path === modelData.path)

          Rectangle {
            anchors.fill: parent
            radius: Commons.Style.space(4)
            color: row.highlighted ? Qt.alpha(Commons.Color.accent, 0.18) : "transparent"
          }

          RowLayout {
            anchors.fill: parent
            anchors.leftMargin: Commons.Style.space(6 + row.modelData.depth * 14)
            anchors.rightMargin: Commons.Style.space(6)
            spacing: Commons.Style.space(5)
            Text {
              text: row.modelData.children
                ? ((pane.local ? root.localCollapsed : root.remoteCollapsed)[row.modelData.path] ? "▸" : "▾")
                : row.modelData.folder ? "▱" : "·"
              color: Commons.Color.muted
              font.pixelSize: Commons.Style.font.body
              horizontalAlignment: Text.AlignHCenter
              Layout.preferredWidth: Commons.Style.space(12)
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
              visible: !pane.local && Boolean(row.modelData.read_only)
              text: strings.t("mountReadOnly")
              color: Commons.Color.muted
              font.pixelSize: Commons.Style.font.bodySmall
            }
            Text {
              visible: !row.modelData.folder && row.modelData.kind !== undefined
              text: strings.t("mountKind." + row.modelData.kind)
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
              if (pane.local && row.modelData.source && event.button === Qt.LeftButton) {
                root.selected = row.modelData
                if (root.creating && root.kinds[kindBox.currentIndex] === "resource"
                    && row.modelData.registered) sourceField.text = row.modelData.path
                ghost.x = event.x
                ghost.y = event.y
              }
            }
            onReleased: if (ghost.Drag.active) ghost.Drag.drop()
            onClicked: function(event) {
              if (event.button === Qt.RightButton) {
                if (pane.local) {
                  localContextMenu.directory = row.modelData.folder
                    ? row.modelData.path : root.parentOf(row.modelData.path)
                  localContextMenu.popup()
                } else {
                  root.contextEntry = row.modelData
                  contextMenu.popup()
                }
              } else if (row.modelData.children) {
                const map = pane.local ? root.localCollapsed : root.remoteCollapsed
                const next = Object.assign({}, map)
                next[row.modelData.path] = !map[row.modelData.path]
                if (pane.local) root.localCollapsed = next
                else root.remoteCollapsed = next
              }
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
