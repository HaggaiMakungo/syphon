import QtQuick
import QtQuick.Controls.Basic
import QtCore
import QtTest
import ".." as Arachne

Item {
    width: 640
    height: 440
    readonly property string completedPath: "C:/Downloads/test #1.bin"

    Arachne.DownloadsPanel {
        id: panel
        anchors.fill: parent
        preferencesLocation: StandardPaths.writableLocation(StandardPaths.TempLocation)
            + "/arachne-completion-test-" + Date.now() + ".ini"
        property var completedTask: ({id: "complete", filename: "test #1.bin", state: "Completed",
            message: "", received: 100, total: 100, canOpenWith: true,
            completedFile: {path: completedPath, url: "file:///C:/Downloads/test%20%231.bin",
                folderUrl: "file:///C:/Downloads/"}})

        function request(method, path, body, done) {
            test.sentPath = path;
            test.reply = done;
        }
    }

    TextField {
        id: clipboardProbe
        visible: false
    }

    TestCase {
        id: test
        name: "DownloadComplete"
        when: windowShown
        property string sentPath: ""
        property var reply

        function init() {
            panel.showCompletionDialogs = true;
            panel.hasTaskSnapshot = false;
            panel.tasks = [];
            panel.pendingCompletions = [];
        }

        function test_openFolderRequestsFileSelection() {
            panel.applyRefresh(true, [panel.completedTask]);
            openDetails();
            mouseClick(control("revealDownloadButton"));
            compare(sentPath, "/tasks/complete/reveal");
            reply(true, {});
            mouseClick(control("closeCompletionButton"));
        }

        function test_draggingCompletedFileOffersMove() {
            panel.applyRefresh(true, [panel.completedTask]);
            openDetails();
            const dragFile = control("completedFileDragHandle");
            compare(dragFile.Drag.supportedActions, Qt.MoveAction);
            compare(dragFile.Drag.proposedAction, Qt.MoveAction);
            verify(dragFile.rightPadding >= 12);
            mouseClick(control("closeCompletionButton"));
        }

        function test_longFilenameKeepsDragHandleInBounds() {
            panel.applyRefresh(true, []);
            const longTask = Object.assign({}, panel.completedTask, {
                id: "long-name",
                filename: "extremely_long_filename_without_spaces_that_used_to_push_the_drag_handle_outside_the_dialog_bounds.tar.gz"
            });
            panel.applyRefresh(true, [longTask]);
            const completion = findChild(panel, "downloadCompletionDialog");
            tryCompare(completion, "visible", true);
            const dragFile = control("completedFileDragHandle");
            const pos = dragFile.mapToItem(completion.contentItem, 0, 0);
            verify(pos.x >= 0);
            verify(pos.x + dragFile.width <= completion.contentItem.width);
            mouseClick(control("closeCompletionButton"));
        }

        function test_pauseConfirmationCanBeCancelled() {
            const task = {id: "non-resumable", state: "Downloading", pauseLosesProgress: true};
            panel.connected = true;
            sentPath = "";
            panel.pauseTransfers([task]);
            const warning = findChild(panel, "pauseWarning");
            tryCompare(warning, "visible", true);
            const messageWell = findChild(warning, "decisionMessageWell");
            verify(messageWell !== null, "decisions should use the woven warning well");
            const remember = findChild(warning, "decisionRememberChoice");
            verify(remember !== null, "decisions should use the woven remember-choice control");
            warning.choose(false);
            tryCompare(warning, "visible", false);
            compare(sentPath, "");
            panel.pauseTransfers([task]);
            tryCompare(warning, "visible", true);
            warning.choose(true);
            compare(sentPath, "/tasks/non-resumable/pause");
            reply(true, {});
        }

        function test_refreshKeepsDownloadListScrollPosition() {
            const downloads = [];
            for (let index = 0; index < 14; ++index) {
                downloads.push({
                    id: "scroll-" + index,
                    filename: "Scroll test " + index + ".bin",
                    state: "Paused",
                    message: "",
                    received: 0,
                    total: 100
                });
            }
            panel.applyRefresh(true, downloads);
            const list = findChild(panel, "downloadsList");
            verify(list !== null, "downloads list should be addressable for scroll behavior");
            tryVerify(() => list.contentHeight > list.height);
            list.contentY = 140;
            tryVerify(() => list.contentY > 0);

            const refreshed = downloads.map(task => Object.assign({}, task, { message: "Updated" }));
            panel.applyRefresh(true, refreshed);

            tryVerify(() => list.contentY > 100);
        }

        function test_automaticDialogsDisabled() {
            panel.applyRefresh(true, []);
            panel.showCompletionDialogs = false;
            panel.applyRefresh(true, [panel.completedTask]);
            const completion = findChild(panel, "downloadCompletionDialog");
            verify(!completion.visible);
            compare(panel.pendingCompletions.length, 0);
            openDetails();
            tryCompare(completion, "visible", true);
            mouseClick(control("closeCompletionButton"));
            tryCompare(completion, "visible", false);
        }

        function openDetails() {
            const actions = control("downloadRowActions");
            mouseClick(actions);
            tryCompare(actions.actionsMenu, "opened", true);
            waitForPolish(actions.actionsMenu.contentItem);
            waitForRendering(actions.actionsMenu.itemAt(0));
            mouseClick(actions.actionsMenu.itemAt(0));
            tryCompare(actions.actionsMenu, "visible", false);
        }

        function control(name) {
            const item = findChild(panel, name);
            verify(item !== null, name);
            tryCompare(item, "visible", true);
            return item;
        }

        function test_details() {
            panel.tasks = [panel.completedTask];
            openDetails();
            mouseClick(control("copyCompletedPathButton"));
            clipboardProbe.paste();
            compare(clipboardProbe.text, completedPath);

            const chooser = control("openWithButton");
            mouseClick(chooser);
            compare(sentPath, "/tasks/complete/open-with");
            verify(!chooser.enabled);
            reply(false, {error: "Chooser unavailable"});
            verify(chooser.enabled);
            mouseClick(chooser);
            reply(true, {});

            const close = control("closeCompletionButton");
            mouseClick(close);
            tryCompare(close, "visible", false);
            openDetails();
            mouseClick(control("closeCompletionButton"));
        }

        function test_reconnect() {
            const history = Object.assign({}, panel.completedTask, {id: "history"});
            panel.applyRefresh(true, [history]);
            const close = findChild(panel, "closeCompletionButton");
            verify(!close.visible);

            panel.applyRefresh(false, {});
            verify(!panel.connected);
            panel.applyRefresh(true, [history, panel.completedTask]);
            verify(panel.connected);
            tryCompare(close, "visible", true);
            mouseClick(close);
            tryCompare(close, "visible", false);

            panel.applyRefresh(true, [history, panel.completedTask]);
            verify(!close.visible);
            compare(panel.pendingCompletions.length, 0);
        }

        function test_queuedCompletions() {
            panel.applyRefresh(true, []);
            mouseClick(control("newDownloadButton"));
            const cancel = control("cancelDownloadOptions");
            const completion = findChild(panel, "downloadCompletionDialog");
            const second = Object.assign({}, panel.completedTask, {id: "second"});

            panel.applyRefresh(true, [panel.completedTask, second]);
            verify(!completion.visible);
            compare(panel.pendingCompletions.length, 2);

            mouseClick(cancel);
            tryCompare(completion, "visible", true);
            compare(completion.task.id, "complete");
            const close = control("closeCompletionButton");
            mouseClick(close);
            tryVerify(() => completion.visible && completion.task.id === "second");
            mouseClick(close);
            tryCompare(completion, "visible", false);
            compare(panel.pendingCompletions.length, 0);
        }

        function test_removedCompletion() {
            panel.applyRefresh(true, []);
            mouseClick(control("newDownloadButton"));
            const cancel = control("cancelDownloadOptions");
            const completion = findChild(panel, "downloadCompletionDialog");
            const second = Object.assign({}, panel.completedTask, {id: "second"});

            panel.applyRefresh(true, [panel.completedTask, second]);
            compare(panel.pendingCompletions.length, 2);
            panel.applyRefresh(true, [second]);
            compare(panel.pendingCompletions.length, 1);

            mouseClick(cancel);
            tryCompare(completion, "visible", true);
            compare(completion.task.id, "second");
            mouseClick(control("closeCompletionButton"));
            tryCompare(completion, "visible", false);
        }

        function test_openCompletionBecomesUnavailable() {
            panel.applyRefresh(true, [panel.completedTask]);
            openDetails();
            const close = control("closeCompletionButton");
            const missing = Object.assign({}, panel.completedTask, {completedFile: null});

            panel.applyRefresh(false, {});
            verify(close.visible);
            panel.applyRefresh(true, [missing]);
            tryCompare(close, "visible", false);
            verify(!control("downloadRowActions").actionsMenu.itemAt(0).visible);
        }
    }
}
