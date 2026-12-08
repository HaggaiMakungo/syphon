import QtQuick
import QtCore
import QtTest
import ".." as Arachne

Item {
    Arachne.Main { id: shell; visible: false }

    TestCase {
        name: "DesktopShortcuts"
        when: windowShown
        function test_playlistDetailsFromFloatingDoesNotRestoreMain() {
            shell.hide();
            const panel = findChild(shell,"downloadsPanel");
            const floating = findChild(shell,"floatingTransfers");
            const details = findChild(panel,"playlistDetailsDialog");
            try {
                panel.tasks = [{id:"playlist",filename:"Studio sessions",state:"Paused",collection:true,received:0,collectionTracks:2,completedTracks:1}];
                floating.playlistDetailsRequested("playlist");
                tryCompare(details,"opened",true);
                compare(shell.visible,false);
                compare(details.floatingWindow.transientParent,null);
            } finally {
                details.close();
                floating.close();
                panel.tasks = [];
                shell.hide();
            }
        }

        function test_openMainFromFloatingWindow() {
            shell.hide();
            shell.page = 1;
            const panel = findChild(shell, "downloadsPanel");
            const floating = findChild(shell, "floatingTransfers");
            try {
                panel.tasks = [{id: "open-main", filename: "Sample.bin", state: "Paused", received: 0}];
                floating.show();
                mouseClick(findChild(floating, "floatingOpenMainButton"));
                tryCompare(shell, "visible", true);
                compare(shell.page, 0);
            } finally {
                floating.close();
                panel.tasks = [];
                shell.hide();
            }
        }

        function test_downloadOptionsDoesNotRestoreHiddenWindow() {
            shell.hide();
            const panel = findChild(shell, "downloadsPanel");
            const options = findChild(panel, "downloadOptionsDialog");
            panel.connected = true;
            try {
                panel.openNewDownload();
                tryCompare(options, "visible", true);
                compare(shell.visible, false);
                compare(options.parent.Window.window.transientParent, null);
            } finally {
                options.close();
                panel.connected = false;
            }
        }

        function test_floatingTransfersOpensWhenDownloadStarts() {
            shell.hide();
            const panel = findChild(shell, "downloadsPanel");
            const floating = findChild(shell, "floatingTransfers");
            const task = { id: "automatic", filename: "Sample.mp4", state: "Paused", received: 0 };
            try {
                panel.tasks = [task];
                compare(floating.visible, false);
                panel.tasks = [Object.assign({}, task, { state: "Starting" })];
                tryCompare(floating, "visible", true);
                compare(shell.visible, false);
                floating.close();
                panel.tasks = [Object.assign({}, task, { state: "Downloading" })];
                compare(floating.visible, false);
                panel.tasks = [task];
                panel.tasks = [Object.assign({}, task, { state: "Starting" })];
                tryCompare(floating, "visible", true);
            } finally {
                floating.close();
                panel.tasks = [];
            }
        }

        function test_floatingTransfersShowsPlaylistEntry() {
            shell.show();
            shell.page = 0;
            const panel = findChild(shell, "downloadsPanel");
            const toggle = findChild(shell, "toggleFloatingTransfers");
            const floating = findChild(shell, "floatingTransfers");
            try {
                panel.tasks = [{
                    id: "playlist", filename: "Studio sessions", state: "Paused",
                    collection: true, collectionTracks: 501, completedTracks: 167,
                    message: "167 of 501 videos saved"
                }];
                mouseClick(toggle);
                tryCompare(floating, "visible", true);
                compare(floating.transfers.length, 1);
                compare(floating.current.filename, "Studio sessions");
                compare(floating.fraction(floating.current), 1 / 3);
                compare(floating.status(floating.current), "Paused · 167 of 501 videos saved");
            } finally {
                floating.close();
                panel.tasks = [];
                shell.hide();
            }
        }

        function test_showFloatingTransfersRecoversAnOffscreenWindow() {
            shell.show();
            const floating = findChild(shell, "floatingTransfers");
            try {
                floating.positioned = true;
                floating.x = shell.Screen.virtualX - floating.width - 20;
                floating.y = shell.Screen.virtualY - floating.height - 20;
                floating.hide();

                shell.showFloatingTransfers();

                tryCompare(floating, "visible", true);
                verify(floating.x + floating.width > shell.Screen.virtualX);
                verify(floating.y + floating.height > shell.Screen.virtualY);
            } finally {
                floating.close();
                shell.hide();
            }
        }

        function test_filterUsesApprovedDropdown() {
            shell.show();
            shell.requestActivate();
            tryCompare(shell, "active", true);
            shell.page = 0;
            const filter = findChild(shell, "weaveFilterButton");
            tryCompare(filter, "currentIndex", 0);
            const menu = findChild(shell, "downloadFilterMenu");
            verify(menu);
            filter.forceActiveFocus();
            keyClick(Qt.Key_Space);
            tryCompare(menu, "opened", true);
            compare(menu.popupType, 0); // Popup.Item
            compare(menu.background.radius, 12);
            compare(menu.padding, 5);
            tryVerify(() => !!menu.contentItem.itemAtIndex(1));
            const activeOption = menu.contentItem.itemAtIndex(1);
            compare(activeOption.text, "Active");
            keyClick(Qt.Key_Down);
            keyClick(Qt.Key_Return);
            tryCompare(filter, "currentIndex", 1);
            compare(findChild(shell, "downloadsPanel").filter, "Active");
            findChild(shell, "downloadsPanel").filter = "All downloads";
            menu.close();
        }

        function test_duplicateDefault() {
            shell.show();
            shell.requestActivate();
            tryCompare(shell, "active", true);
            const panel = findChild(shell, "downloadsPanel");
            panel.preferencesLocation = StandardPaths.writableLocation(StandardPaths.TempLocation)
                + "/arachne-shortcuts-" + Date.now() + ".ini";
            panel.duplicatePreference = "";
            shell.page = 1;
            const selector = findChild(shell, "duplicateDefault");
            const reset = findChild(shell, "resetSaveFolder");
            const originalText = reset.text;
            reset.text = "Use the default Downloads folder provided by the operating system";
            const settingsView = findChild(shell, "settingsView");
            shell.width = shell.minimumWidth;
            shell.height = shell.minimumHeight;

            selector.forceActiveFocus();

            const singleConnection = findChild(shell, "defaultSingleConnection");
            singleConnection.forceActiveFocus();
            tryVerify(() => settingsView.contentItem.contentY <= singleConnection.y);
            selector.forceActiveFocus();
            tryVerify(() => selector.y + selector.height <= settingsView.contentItem.contentY + settingsView.contentItem.height + 1);


            reset.text = originalText;
            shell.width = 800;
            shell.height = 540;
            tryCompare(selector, "currentIndex", 0);
            waitForPolish(settingsView);
            settingsView.contentItem.contentY = Math.max(0, selector.y + selector.height - settingsView.contentItem.height);
            selector.popup.open();
            tryCompare(selector.popup, "opened", true);
            waitForPolish(selector.popup.contentItem);
            waitForRendering(selector.popup.contentItem.itemAtIndex(2));
            mouseClick(selector.popup.contentItem.itemAtIndex(2));
            tryCompare(panel, "duplicatePreference", "numbered");
            selector.popup.open();
            tryCompare(selector.popup, "opened", true);
            waitForPolish(selector.popup.contentItem);
            waitForRendering(selector.popup.contentItem.itemAtIndex(0));
            mouseClick(selector.popup.contentItem.itemAtIndex(0));
            tryCompare(panel, "duplicatePreference", "");
            selector.forceActiveFocus();
            tryCompare(selector, "activeFocus", true);
            keyClick(Qt.Key_End);
            tryCompare(panel, "duplicatePreference", "replace");
            keyClick(Qt.Key_Space);
            tryCompare(selector.popup, "visible", true);
            keyClick(Qt.Key_Up);
            tryCompare(selector, "highlightedIndex", 2);
            keyClick(Qt.Key_Escape);
            tryCompare(selector.popup, "visible", false);
            compare(panel.duplicatePreference, "replace");
            selector.forceActiveFocus();
            keyClick(Qt.Key_Space);
            tryCompare(selector.popup, "visible", true);
            keyClick(Qt.Key_Up);
            keyClick(Qt.Key_Return);
            tryCompare(panel, "duplicatePreference", "numbered");
            reset.text = originalText;
            shell.hide();
        }

        function test_folderActionsLayout() {
            shell.show();
            shell.page = 1;
            const choose = findChild(shell, "chooseSaveFolder");
            const reset = findChild(shell, "resetSaveFolder");
            const originalWidth = shell.width;
            const originalLabel = reset.text;
            try {
                shell.width = 1000;

                tryVerify(() => Math.abs(choose.y - reset.y) <= 1 && reset.x !== choose.x);

                // Simulate a longer translated label to cross the layout threshold.
                reset.text = "Use the default Downloads folder provided by the operating system";
                shell.width = shell.minimumWidth;
                tryVerify(() => reset.y > choose.y);

                shell.width = 1200;
                tryVerify(() => Math.abs(choose.y - reset.y) <= 1 && reset.x !== choose.x);
            } finally {
                reset.text = originalLabel;
                shell.width = originalWidth;
                shell.hide();
            }
        }

        function test_navigation() {
            shell.show();
            shell.requestActivate();
            tryCompare(shell, "active", true);
            const panel = findChild(shell, "downloadsPanel");
            const search = findChild(shell, "downloadSearch");
            const source = findChild(panel, "source");

            shell.page = 1;
            const saveFolder = findChild(shell, "settingsSaveFolder");
            const resetFolder = findChild(shell, "resetSaveFolder");
            compare(saveFolder.text, panel.savedDownloadFolder || panel.defaultDownloadFolder);
            compare(resetFolder.enabled, panel.savedDownloadFolder !== "");
            keyClick(Qt.Key_N, Qt.ControlModifier);
            compare(shell.page, 1);
            verify(!panel.modalOpen);

            search.text = "archive";
            keyClick(Qt.Key_F, Qt.ControlModifier);
            compare(shell.page, 0);
            verify(search.activeFocus);
            compare(search.selectedText, "archive");
            const clearSearch = findChild(shell, "clearDownloadSearch");
            verify(clearSearch.visible);
            mouseClick(clearSearch);
            compare(panel.query, "");
            verify(search.activeFocus);
            verify(!clearSearch.visible);

            panel.connected = true;
            panel.tasks = [{id: "archive", filename: "archive.zip", state: "Paused",
                message: "", received: 0, total: 100}];
            search.text = "missing";
            panel.filter = "Failed";
            const reset = findChild(panel, "resetDownloadFilters");
            const count = findChild(panel, "downloadCount");
            tryCompare(reset, "visible", true);
            compare(count.text, "0 of 1 download");
            mouseClick(reset);
            compare(panel.query, "");
            compare(panel.filter, "All downloads");
            tryCompare(reset, "visible", false);
            compare(count.text, "1 download");

            panel.tasks = panel.tasks.concat([
                {id: "cancelled", filename: "cancelled.zip", state: "Cancelled", message: "", received: 0, total: 100}
            ]);
            panel.filter = "Cancelled";
            search.text = "  CANCELLED  ";
            tryCompare(count, "text", "1 of 2 downloads");
            tryCompare(count, "text", "1 of 2 downloads");
            search.text = "archive";
            tryCompare(count, "text", "0 of 2 downloads");

            shell.page = 2;
            panel.connected = true;
            keyClick(Qt.Key_N, Qt.ControlModifier);
            compare(shell.page, 0);
            tryCompare(panel, "modalOpen", true);
            tryCompare(source, "activeFocus", true);
            source.text = "https://example.com/archive.zip";

            keyClick(Qt.Key_N, Qt.ControlModifier);
            keyClick(Qt.Key_F, Qt.ControlModifier);
            verify(source.activeFocus);
            compare(source.text, "https://example.com/archive.zip");

            keyClick(Qt.Key_Escape);
            tryCompare(panel, "modalOpen", false);
            shell.close();
        }
    }
}












