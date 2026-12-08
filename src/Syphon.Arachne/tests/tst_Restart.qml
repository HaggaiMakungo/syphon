import QtQuick
import QtQuick.Window
import QtTest
import ".." as Arachne

Item {
    width: 640
    height: 440

    Arachne.DownloadsPanel {
        id: panel
        anchors.fill: parent
        connected: true

        function command(path, body, done, conflict) {
            test.sentPath = path;
        }
    }

    TestCase {
        id: test
        name: "RestartDownload"
        when: windowShown
        property string sentPath: ""

        function button(name) {
            const item = findChild(panel, name);
            verify(item !== null, name);
            tryCompare(item, "visible", true);
            return item;
        }

        function test_restart_data() {
            return [
                {tag: "keep_paused", state: "Paused", confirm: false},
                {tag: "restart_paused", state: "Paused", confirm: true},
                {tag: "restart_failed", state: "Failed", confirm: true},
                {tag: "restart_cancelled", state: "Cancelled", confirm: true},
                {tag: "completed", state: "Completed", confirm: false}
            ];
        }
        function test_openOriginalPageBelowRestart() {
            panel.tasks = [{id:"page",filename:"movie.mp4",state:"Paused",message:"",received:0,total:100,
                sourcePage:"https://example.test/watch/episode"}];
            mouseClick(button("downloadRowActions"));
            const menu = findChild(panel,"downloadRowMenu");
            tryCompare(menu,"opened",true);
            const restart = findChild(menu,"restartDownloadButton");
            const page = findChild(menu,"openDownloadSourcePageButton");
            verify(page !== null && page.visible);
            waitForPolish(menu.contentItem);
            verify(page.y > restart.y);
            compare(page.text,"Open original page");
            menu.close();
        }

        function test_restart(row) {
            sentPath = "";
            panel.tasks = [{id: "test", filename: "transfer.bin", state: row.state,
                message: "", received: 100, total: 200, restartRequired: true}];
            const actions = button("downloadRowActions");
            mouseClick(actions);
            const menu = actions.actionsMenu;
            tryCompare(menu, "opened", true);
            // A live refresh replaces the task snapshot while the menu is open.
            panel.tasks = [Object.assign({}, panel.tasks[0], {message: "Refreshed"})];
            waitForPolish(panel);
            compare(menu.opened, true);
            compare(menu.task.message, "Refreshed");
            waitForPolish(menu.contentItem);
            const restart = menu.itemAt(2);
            verify(restart !== null);
            tryCompare(restart, "visible", row.state !== "Completed");
            if (!restart.visible) {
                menu.close();
                tryCompare(menu, "visible", false);
                return;
            }

            waitForRendering(restart);
            mouseClick(restart);
            tryCompare(menu, "visible", false);
            const confirm = button("confirmRestartButton");
            tryCompare(findChild(panel, "restartDownloadDialog"), "opened", true);
            tryCompare(confirm.Window.window, "active", true);
            compare(sentPath, "");
            mouseClick(row.confirm ? confirm : button("cancelRestartButton"));
            tryCompare(confirm, "visible", false);
            compare(sentPath, row.confirm ? "/tasks/test/restart" : "");
        }
    }
}
