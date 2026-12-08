import QtQuick
import QtCore
import QtQuick.Controls.Basic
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
        preferencesLocation: StandardPaths.writableLocation(StandardPaths.TempLocation)
            + "/arachne-options-test-" + Date.now() + ".ini"

        function request(method, path, body, done) {
            if (path === "/media/filename") {
                done(false, {});
                return;
            }
            test.submissions = test.submissions.concat([{method, path, body}]);
            done(test.acceptSubmission, {error: "Invalid destination"});
        }
    }

    TestCase {
        id: test
        name: "DownloadOptions"
        when: windowShown
        property var submissions: []
        property bool acceptSubmission: true

        function control(name) {
            const child = findChild(panel, name);
            verify(child !== null, name);
            tryCompare(child, "visible", true);
            if (child.Window.window !== panel.Window.window)
                tryCompare(child.Window.window, "active", true);
            if (name === "source")
                tryCompare(findChild(panel, "downloadOptionsDialog"), "opened", true);
            return child;
        }

        function fill(folder) {
            const source = control("source");
            source.forceActiveFocus();
            tryCompare(source, "activeFocus", true);
            source.text = "https://example.com/transfer.bin?download=1";
            control("filename").forceActiveFocus();
            compare(control("filename").text, "transfer.bin");
            control("destination").text = folder;
        }

        function test_scrollbarHiddenWhenFormFits() {
            const window = panel.Window.window;
            const originalHeight = window.height;
            const dialog = findChild(panel, "downloadOptionsDialog");
            try {
                window.height = 540;
                panel.openNewDownload();
                tryCompare(dialog, "opened", true);
                const view = dialog.contentItem;
                const bar = view.ScrollBar.vertical;
                tryCompare(bar, "visible", false);
                verify(view.Window.window !== window);
                const floating = view.Window.window;
                const dragArea = findChild(dialog.header, "windowDragArea");
                verify(dragArea);
                const initialX = floating.x;
                const initialWidth = floating.width;
                mouseDrag(dragArea, 100, dragArea.height / 2, 60, 0);
                tryVerify(() => floating.x > initialX + 20);
                compare(floating.width, initialWidth);
                compare(floating.minimumWidth, floating.maximumWidth);
                const dialogHeight = dialog.height;
                window.height = 280;
                tryVerify(() => dialog.height > window.height);
                compare(dialog.height, dialogHeight);
                tryCompare(bar, "visible", false);
            } finally {
                dialog.close();
                window.height = originalHeight;
            }
        }

        function test_downloadOptions() {
            mouseClick(control("newDownloadButton"));
            verify(!control("queueDownloadButton").enabled);
            fill("/downloads");
            mouseClick(control("rememberFolder"));
            mouseClick(control("singleConnection"));
            mouseClick(control("queueDownloadButton"));
            compare(submissions[0], {method: "POST", path: "/tasks", body: {
                url: "https://example.com/transfer.bin?download=1", filename: "transfer.bin",
                folder: "/downloads", automaticFilename: true, singleConnection: true, duplicateChoice: "", start: false
            }});

            mouseClick(control("newDownloadButton"));
            compare(control("destination").text, "/downloads");
            verify(control("rememberFolder").checked);
            verify(!control("singleConnection").checked);
            fill("/different");
            mouseClick(control("cancelDownloadOptions"));
            compare(submissions.length, 1);

            mouseClick(control("newDownloadButton"));
            compare(control("destination").text, "/downloads");
            fill("/rejected");
            acceptSubmission = false;
            mouseClick(control("startDownloadButton"));
            verify(control("startDownloadButton").visible);
            compare(panel.errorText, "Invalid destination");
            mouseClick(control("cancelDownloadOptions"));

            mouseClick(control("newDownloadButton"));
            compare(control("destination").text, "/downloads");
            fill("/downloads");
            mouseClick(control("rememberFolder"));
            acceptSubmission = true;
            mouseClick(control("startDownloadButton"));
            compare(submissions.length, 3);
            verify(submissions[2].body.start);

            mouseClick(control("newDownloadButton"));
            compare(control("destination").text, StandardPaths.writableLocation(StandardPaths.DownloadLocation));
            verify(!control("rememberFolder").checked);
            mouseClick(control("cancelDownloadOptions"));
        }

        function test_playlistDownloadNow() {
            submissions = [];
            acceptSubmission = true;
            panel.openNewDownload();
            control("source").text = "https://www.youtube.com/playlist?list=PLfixture";
            control("destination").text = "/downloads";
            const review = findChild(panel, "youtubePlaylistReview");
            review.reviewId = "review";
            review.positions = [1, 2];
            const start = control("startYoutubePlaylist");
            verify(start.enabled);
            mouseClick(start);
            compare(submissions[0], {method: "POST", path: "/youtube/playlist/queue", body: {
                id: "review", positions: [1, 2], folder: "/downloads", format: "best", start: true
            }});
            submissions = [];
        }

        function test_urlWithoutFilename() {
            mouseClick(control("newDownloadButton"));
            const source = control("source");
            source.forceActiveFocus();
            tryCompare(source, "activeFocus", true);
            source.text = "https://example.com/?download=1";
            control("filename").forceActiveFocus();
            compare(control("filename").text, "download");
            mouseClick(control("cancelDownloadOptions"));
        }

        function test_rememberedDuplicateSubmission() {
            submissions = [];
            panel.duplicatePreference = "numbered";
            mouseClick(control("newDownloadButton"));
            fill("/downloads");
            mouseClick(control("queueDownloadButton"));
            compare(submissions.length, 1);
            compare(submissions[0].body.duplicateChoice, "numbered");
            panel.duplicatePreference = "";
        }

        function test_singleConnectionDefault() {
            panel.preferSingleConnection = true;
            mouseClick(control("newDownloadButton"));
            verify(control("singleConnection").checked);
            mouseClick(control("singleConnection"));
            verify(!control("singleConnection").checked);
            mouseClick(control("cancelDownloadOptions"));
            mouseClick(control("newDownloadButton"));
            verify(control("singleConnection").checked);
            mouseClick(control("cancelDownloadOptions"));
            panel.preferSingleConnection = false;
        }

        function test_urlChanges() {
            mouseClick(control("newDownloadButton"));
            const source = control("source");
            const filename = control("filename");

            source.forceActiveFocus();
            tryCompare(source, "activeFocus", true);
            source.text = "https://example.com/first.bin";
            filename.forceActiveFocus();
            compare(filename.text, "first.bin");

            source.forceActiveFocus();
            source.text = "https://example.com/second.bin";
            filename.forceActiveFocus();
            compare(filename.text, "second.bin");

            source.forceActiveFocus();
            source.text = "";
            filename.forceActiveFocus();
            compare(filename.text, "");

            filename.text = "my-copy.bin";
            source.forceActiveFocus();
            source.text = "https://example.com/third.bin";
            filename.forceActiveFocus();
            compare(filename.text, "my-copy.bin");
            mouseClick(control("cancelDownloadOptions"));
        }

        function test_unsupportedSource() {
            mouseClick(control("newDownloadButton"));
            control("filename").text = "transfer.bin";
            control("destination").text = "/downloads";
            control("source").text = "ftp://example.com/transfer.bin";
            const message = control("sourceValidationMessage");
            verify(!control("queueDownloadButton").enabled);
            verify(!control("startDownloadButton").enabled);
            control("source").text = "https://user:password@example.com/transfer.bin";
            verify(message.visible);
            compare(message.text, "Remove the username and password from the URL.");
            verify(!control("startDownloadButton").enabled);
            control("source").text = "https://example.com/@files/transfer.bin?owner=@team";
            verify(!message.visible);
            verify(control("queueDownloadButton").enabled);
            verify(control("startDownloadButton").enabled);
            mouseClick(control("cancelDownloadOptions"));
        }
    }
}
