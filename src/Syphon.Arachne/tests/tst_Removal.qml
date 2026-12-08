import QtQuick
import QtQuick.Controls.Basic
import QtTest
import ".." as Arachne

Item {
    visible: true
    width: 640
    height: 440

    Arachne.DownloadsPanel {
        id: panel
        anchors.fill: parent
        connected: true
        function command(path, body, done, conflict) {
            test.sentPath = path;
            test.sentBody = body;
            done();
        }
    }

    TestCase {
        id: test
        name: "RemoveDownload"
        when: windowShown
        property string sentPath: ""
        property var sentBody

        function init() {
            sentPath = "";
            sentBody = null;
            panel.tasks = [{id: "test", filename: "transfer.bin", state: "Paused", message: "", received: 100, total: 200}];
        }

        function button(name) {
            const item = findChild(panel, name);
            verify(item !== null, name);
            tryCompare(item, "visible", true);
            return item;
        }

        function test_removal_data() {
            return [
                {tag: "cancel", completed: false, select: false, cancel: true},
                {tag: "keep_partial", completed: false, select: false, cancel: false},
                {tag: "delete_partial", completed: false, select: true, cancel: false},
                {tag: "completed", completed: true, select: false, cancel: false}
            ];
        }

        function test_removal(row) {
            if (row.completed)
                panel.tasks = [{id: "test", filename: "transfer.bin", state: "Completed", message: "", received: 200, total: 200}];
            const actions = button("downloadRowActions");
            mouseClick(actions);
            const menu = actions.actionsMenu;
            tryCompare(menu, "opened", true);
            waitForPolish(menu.contentItem);
            mouseClick(menu.itemAt(menu.count - 1));
            const confirm = button("confirmRemovalButton");
            const checkbox = findChild(panel, "deleteUnfinishedData");
            compare(checkbox.visible, !row.completed);
            compare(checkbox.checked, false);
            if (row.select) {
                mouseClick(checkbox);
                compare(checkbox.checked, true);
            }
            mouseClick(row.cancel ? button("keepDownloadButton") : confirm);
            tryCompare(confirm, "visible", false);
            compare(sentPath, row.cancel ? "" : "/tasks/test/remove");
            if (!row.cancel)
                compare(sentBody.deletePartial, row.select);
        }
    }
}


