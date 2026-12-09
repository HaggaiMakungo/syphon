import QtQuick
import QtQuick.Window
import QtCore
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
            + "/arachne-duplicate-test-" + Date.now() + ".ini"

        function request(method, path, body, done) {
            test.submissions = test.submissions.concat(body.duplicateChoice);
            if (test.submissions.length === 1)
                done(test.firstResponseOk, {duplicate: true, filename: body.filename, canReplace: test.canReplace});
            else
                done(true, {duplicateResolved: true});
        }
    }

    TestCase {
        id: test
        name: "DuplicateDownload"
        when: windowShown
        property var submissions: []
        property bool canReplace: true
        property bool firstResponseOk: false

        function control(name) {
            const child = findChild(panel, name);
            verify(child !== null, name);
            tryCompare(child, "visible", true);
            if (child.Window.window !== panel.Window.window)
                tryCompare(child.Window.window, "active", true);
            return child;
        }

        function test_duplicate_data() {
            return [
                {tag: "cancel", choice: "", remember: false, replaceAvailable: true},
                {tag: "existing", choice: "existing", remember: false, replaceAvailable: true},
                {tag: "numbered", choice: "numbered", remember: true, replaceAvailable: true},
                {tag: "replace", choice: "replace", remember: false, replaceAvailable: true},
                {tag: "replacement_unavailable", choice: "existing", remember: false, replaceAvailable: false},
                {tag: "decision_response", choice: "existing", remember: false, replaceAvailable: false, responseOk: true}
            ];
        }

        function test_duplicate(row) {
            submissions = [];
            canReplace = row.replaceAvailable;
            firstResponseOk = row.responseOk || false;
            panel.duplicatePreference = "";
            mouseClick(control("newDownloadButton"));
            control("source").text = "https://example.com/transfer.bin";
            control("filename").text = "transfer.bin";
            control("destination").text = "/downloads";
            mouseClick(control("queueDownloadButton"));
            const confirm = control("confirmDuplicate");
            compare(control("replace").enabled, canReplace);
            verify(control("keep").checked);
            verify(!control("rememberDuplicateChoice").checked);

            if (row.choice === "") {
                mouseClick(control("cancelDuplicate"));
                compare(submissions.length, 1);
                findChild(panel, "downloadOptionsDialog").close();
                tryCompare(findChild(panel, "downloadOptionsDialog"), "opened", false);
                return;
            }

            if (row.choice !== "existing")
                mouseClick(control(row.choice));
            if (row.remember)
                mouseClick(control("rememberDuplicateChoice"));
            mouseClick(confirm);
            compare(submissions, ["", row.choice]);
            compare(panel.duplicatePreference, row.remember ? row.choice : "");
        }
    }
}

