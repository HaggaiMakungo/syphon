import QtQuick
import QtCore
import QtTest
import "../../src/Syphon.Arachne" as Arachne

Item {
    width: 640
    height: 440
    Arachne.DownloadsPanel {
        id: panel
        anchors.fill: parent
        connected: true
        preferencesLocation: StandardPaths.writableLocation(StandardPaths.TempLocation) + "/syphon-http-test-" + Date.now() + ".ini"
    }
    TestCase {
        name: "HttpResponses"
        when: windowShown
        readonly property string folder: Qt.application.arguments.find(arg => arg.startsWith("syphon-test-folder=")).slice(19)
        function payload(choice) {
            return {url: "https://example.test/fixture.bin", folder, filename: "existing.bin", start: false,
                singleConnection: false, automaticFilename: false, duplicateChoice: choice};
        }
        function test_actualDialogOpensForDuplicate() {
            panel.connected = true;
            panel.openNewDownload();
            const options = findChild(panel, "downloadOptionsDialog");
            tryCompare(options, "opened", true);
            findChild(panel, "source").text = "https://example.test/fixture.bin";
            findChild(panel, "filename").text = "existing.bin";
            findChild(panel, "destination").text = folder;
            const queue = findChild(panel, "queueDownloadButton");
            tryCompare(queue, "enabled", true);
            mouseClick(queue);
            const duplicate = findChild(panel, "duplicateDownloadDialog");
            tryCompare(duplicate, "visible", true);
            compare(panel.errorText, "");
            verify(findChild(panel, "confirmDuplicate").enabled);
            mouseClick(findChild(panel, "cancelDuplicate"));
            options.close();
            tryCompare(options, "opened", false);
        }
        function test_duplicateDecisionSurvivesHttp() {
            verify(panel.endpoint.length > 0, "Run with scripts/test-qt-http.py");
            panel.errorText = "";
            panel.connected = true;
            let decision = null;
            let accepted = false;
            panel.command("/tasks", payload(""), () => { accepted = true; }, data => { decision = data; });
            tryVerify(() => !panel.busy, 10000);
            verify(decision !== null, "Duplicate decision was lost: " + panel.errorText);
            compare(decision.filename, "existing.bin");
            compare(decision.canReplace, false);
            compare(accepted, false);
            compare(panel.errorText, "");
        }
        function test_validationErrorSurvivesHttp() {
            let response = null;
            const body = payload("");
            body.folder = "relative-folder";
            panel.request("POST", "/tasks", body, (ok, data) => { response = {ok, data}; });
            tryVerify(() => response !== null, 10000);
            compare(response.ok, false);
            verify(response.data.error.includes("absolute folder"));
        }
        function test_keepExistingAcknowledgesOnlyAfterDecision() {
            panel.connected = true;
            panel.errorText = "";
            let accepted = null;
            let conflicted = false;
            panel.command("/tasks", payload("existing"), data => { accepted = data; }, () => { conflicted = true; });
            tryVerify(() => !panel.busy, 10000);
            verify(accepted !== null && accepted.id.length > 0);
            compare(accepted.duplicateResolved, true);
            compare(conflicted, false);
            compare(panel.errorText, "");
        }
        function test_z_cancelPreservesQueueEntry() {
            let tasks = null;
            panel.request("GET", "/tasks", null, (ok, data) => { if (ok) tasks = data; });
            tryVerify(() => tasks !== null, 10000);
            const task = tasks.find(item => item.filename === "existing.bin");
            verify(task !== undefined);
            compare(task.state, "Paused");
            let cancelled = false;
            panel.request("POST", "/tasks/" + task.id + "/cancel", null, (ok) => { cancelled = ok; });
            tryVerify(() => cancelled, 10000);
            tasks = null;
            panel.request("GET", "/tasks", null, (ok, data) => { if (ok) tasks = data; });
            tryVerify(() => tasks !== null, 10000);
            compare(tasks.find(item => item.id === task.id).state, "Cancelled");
        }
        function test_z_cancelRunningDownload() {
            const url = Qt.application.arguments.find(arg => arg.startsWith("syphon-test-url=")).slice(16);
            let saved = null;
            panel.request("POST", "/tasks", {url, folder, filename: "running.bin", start: true,
                singleConnection: true, automaticFilename: false, duplicateChoice: ""}, (ok, data) => { if (ok) saved = data; });
            tryVerify(() => saved !== null, 10000);
            let active = false;
            for (let attempt = 0; attempt < 40 && !active; attempt++) {
                let tasks = null;
                panel.request("GET", "/tasks", null, (ok, data) => { if (ok) tasks = data; });
                tryVerify(() => tasks !== null, 10000);
                active = tasks.some(item => item.id === saved.id && item.state === "Downloading" && item.received > 0);
                if (!active) wait(50);
            }
            verify(active, "Fixture never started downloading");
            let cancelled = false;
            panel.request("POST", "/tasks/" + saved.id + "/cancel", null, ok => { cancelled = ok; });
            tryVerify(() => cancelled, 10000);
            let tasks = null;
            panel.request("GET", "/tasks", null, (ok, data) => { if (ok) tasks = data; });
            tryVerify(() => tasks !== null, 10000);
            compare(tasks.find(item => item.id === saved.id).state, "Cancelled");
        }
        function test_z_cancelWholePlaylist() {
            let tasks = null;
            panel.request("GET", "/tasks", null, (ok, data) => { if (ok) tasks = data; });
            tryVerify(() => tasks !== null, 10000);
            const groups = tasks.filter(item => item.collection && !item.filename.startsWith("Recovery "));
            compare(groups.length, 2);
            for (const group of groups) {
                compare(group.state, "Paused");
                let cancelled = false;
                panel.request("POST", "/tasks/" + group.id + "/cancel", null, ok => { cancelled = ok; });
                tryVerify(() => cancelled, 10000);
                tasks = null;
                panel.request("GET", "/tasks", null, (ok, data) => { if (ok) tasks = data; });
                tryVerify(() => tasks !== null, 10000);
                const result = tasks.find(item => item.id === group.id);
                compare(result.state, "Cancelled");
                verify(result.message.includes("2 cancelled"));
                verify(!result.message.includes("failed"));
            }
        }
        function getItems(id) {
            let items = null;
            panel.request("GET", "/tasks/" + id + "/items", null, (ok, data) => { if (ok) items = data.items; });
            tryVerify(() => items !== null, 10000);
            return items;
        }
        function test_y_playlistDialogUsesRealHttp() {
            panel.connected = true;
            panel.refresh();
            tryVerify(() => panel.tasks.some(task => task.filename.startsWith("Recovery ")),10000);
            const group = panel.tasks.find(task => task.filename.startsWith("Recovery "));
            panel.showPlaylistDetails(group.id);
            const dialog = findChild(panel,"playlistDetailsDialog");
            tryCompare(dialog,"opened",true);
            tryCompare(dialog,"failedCount",1,10000);
            mouseClick(findChild(dialog,"playlistFailedFilter"));
            tryCompare(findChild(dialog,"playlistItemsList"),"count",1);
            tryCompare(findChild(dialog,"retryFailedItemsButton"),"enabled",true);
            mouseClick(findChild(dialog,"retryFailedItemsButton"));
            tryVerify(() => dialog.feedback.includes("need attention"),10000);
            verify(dialog.feedback.includes("sign in"));
            dialog.close();
        }
        function test_x_failedOnlyRetryPreservesNeighbours() {
            let tasks = null;
            panel.request("GET", "/tasks", null, (ok, data) => { if (ok) tasks = data; });
            tryVerify(() => tasks !== null, 10000);
            const groups = tasks.filter(item => item.filename.startsWith("Recovery "));
            compare(groups.length,2);
            for (const group of groups) {
                let items = getItems(group.id);
                compare(items.length,6);
                compare(items.filter(item => item.state === "Failed").length,3);
                verify(items.every(item => item.url === undefined && item.diagnostic === undefined));
                const failures = items.filter(item => item.state === "Failed");
                verify(failures.some(item => item.recovery.action === "source"));
                verify(failures.some(item => item.recovery.action === "restart"));
                let result = null;
                panel.request("POST", "/tasks/" + group.id + "/retry-failed", null, (ok, data) => { if (ok) result = data; });
                tryVerify(() => result !== null,10000);
                compare(result.retried,2);
                compare(result.blocked.length,1);
                verify(result.blocked[0].message.includes("sign in"));
                for (let attempt=0;attempt<80;attempt++) {
                    items = getItems(group.id);
                    if (items.filter(item => item.state === "Completed").length === 3) break;
                    wait(50);
                }
                compare(items.filter(item => item.state === "Completed").length,3);
                compare(items.filter(item => item.state === "Paused").length,1);
                compare(items.filter(item => item.state === "Cancelled").length,1);
                compare(items.filter(item => item.state === "Failed").length,1);
                result = null;
                panel.request("POST", "/tasks/" + group.id + "/retry-failed", null, (ok, data) => { if (ok) result = data; });
                tryVerify(() => result !== null,10000);
                compare(result.retried,0);
                compare(result.blocked.length,1);
            }
        }
    }
}
