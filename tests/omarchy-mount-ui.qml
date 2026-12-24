// An isolated offscreen window using the real plugin and a temporary config.
import QtQuick
import Quickshell
import qs.Commons as Commons
import "plugin" as Plugin

ShellRoot {
  Window {
    id: win
    visible: true
    width: 780
    height: 590
    color: Commons.Color.background
    Plugin.MountTree {
      id: tree
      anchors.fill: parent
      anchors.margins: 18
    }
    property int step: 0
    property string revision: ""
    function require(ok, description) {
      if (ok) return true
      console.error("FAIL mount manager fixture:", description)
      Qt.exit(1)
      return false
    }
    Component.onCompleted: tree.openFor("user", false)
    Timer {
      interval: 150
      running: true
      repeat: true
      onTriggered: {
        if (tree.operation) return
        if (win.step === 0) {
          if (!win.require(tree.host && tree.target === "demo@example.test", "load receiver")) return
          if (!win.require(tree.label(tree.host) === "work  ·  example.test:443", "receiver label")) return
          if (!win.require(tree.effective().some(row => row.path === "/notes" && row.mode === "0550"), "load mount and mode")) return
          if (!win.require(tree.leftRows.some(row => row.transport === "http"), "local transport metadata")) return
          win.revision = tree.snapshot.revision
          tree.toggleRow({path:"/", children:true},false,true)
          if (!win.require(tree.remoteCollapsed["/"] === true, "collapse root")) return
          tree.toggleRow({path:"/", children:true},false,false)
          tree.createAt("/")
          if (!win.require(tree.creating && !tree.creatingLocal, "open mount draft")) return
          tree.creating = false // same state transition as the Cancel button
          if (!win.require(tree.snapshot.revision === win.revision, "cancel retains revision")) return
          // The same revision-bound backend call the form submit button uses;
          // only this test's isolated config is changed.
          tree.mount("/fixture-new", "", tree.target, null, "0500")
          win.step = 1
        } else if (win.step === 1) {
          if (!win.require(tree.effective().some(row => row.path === "/fixture-new" && row.mode === "0500" && row.host === tree.target), "save mount and mode")) return
          if (!win.require(tree.snapshot.revision !== win.revision, "changed revision")) return
          win.revision = tree.snapshot.revision
          tree.request("tree")
          win.step = 2
        } else if (win.step === 2) {
          if (!win.require(tree.snapshot.revision === win.revision, "reopen saved revision")) return
          const item = tree.effective().find(row => row.path === "/fixture-new")
          if (!win.require(item && item.editable && item.mode === "0500", "reopen saved mount")) return
          tree.editEntry(item)
          if (!win.require(tree.editorEntry.key === item.key && tree.creating, "same edit target")) return
          tree.creating = false
          const prior = tree.snapshot.revision
          tree.mount("/fixture-new", "", tree.target, null, "0644")
          win.revision = prior
          win.step = 3
        } else if (win.step === 3) {
          if (!win.require(tree.snapshot.revision === win.revision && tree.message !== "", "duplicate mount failure retains original revision")) return
          if (!win.require(tree.effective().some(row => row.path === "/fixture-new" && row.mode === "0500"), "duplicate preserves original mode")) return
          tree.request("tree")
          win.step = 4
        } else if (win.step === 4) {
          if (!win.require(tree.snapshot.revision === win.revision && tree.message === "", "recover after failed edit")) return
          const preview = Quickshell.env("SSMCP_UI_PREVIEW")
          win.step = 7
          if (preview) {
            tree.grabToImage(result => {
              if (!win.require(result.saveToFile(preview), "preview capture")) return
              win.width=460
              win.step=5
            })
          } else {
            win.width=460
            win.step=5
          }
        } else if (win.step === 5) {
          if (!win.require(tree.compact, "compact width")) return
          const preview = Quickshell.env("SSMCP_UI_NARROW_PREVIEW")
          win.step = 6
          if (preview) tree.grabToImage(result => {
            if (!win.require(result.saveToFile(preview), "narrow preview capture")) return
            console.log("PASS mount manager fixture")
            Qt.quit()
          })
          else {
            console.log("PASS mount manager fixture")
            Qt.quit()
          }
        }
      }
    }
  }
}
