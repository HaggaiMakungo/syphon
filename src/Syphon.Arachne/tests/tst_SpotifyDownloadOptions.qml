import QtQuick
import QtCore
import QtTest
import ".." as Arachne

Item {
    width: 800
    height: 600

    Arachne.DownloadsPanel {
        id: panel
        anchors.fill: parent
        connected: true
        preferencesLocation: StandardPaths.writableLocation(StandardPaths.TempLocation)
            + "/syphon-spotify-test-" + Date.now() + ".ini"

        function request(method, path, body, done) {
            const tracks = [
                { title: "First", url: "https://open.spotify.com/track/AAAAAAAAAAAAAAAAAAAAAA" },
                { title: "Second", url: "https://open.spotify.com/track/BBBBBBBBBBBBBBBBBBBBBB" }
            ];
            if (path === "/music/album") {
                test.lookups++;
                done(true, { title: "Fixture", kind: "album", tracks });
            } else if (path === "/music/match") {
                test.matches = test.matches.concat(body.url);
                done(!body.url.endsWith("BBBBBBBBBBBBBBBBBBBBBB"),
                    { id: "fixture-match", filename: "First.mp3", error: "No reliable match" });
            } else if (path === "/music/collection") {
                test.queued = test.queued.concat(body);
                done(true, { added: 1 });
            } else {
                done(true, []);
            }
        }
    }

    TestCase {
        id: test
        name: "SpotifyDownloadOptions"
        when: windowShown
        property int lookups: 0
        property var matches: []
        property var queued: []

        function test_autoLookupAndQueueAll() {
            panel.openNewDownload();
            const source = findChild(panel, "source");
            source.text = "https://open.spotify.com/album/CCCCCCCCCCCCCCCCCCCCCC?si=" + "x".repeat(240);
            const selection = findChild(panel, "spotifyTrackSelection");
            tryCompare(selection, "count", 3);
            compare(lookups, 1);
            compare(selection.currentText, "All tracks");
            const form = selection.parent;
            tryVerify(() => selection.x + selection.width <= form.width + 1);
            const sourceRow = source.parent;
            tryVerify(() => source.x + source.width <= sourceRow.width + 1);
            selection.popup.open();
            tryCompare(selection.popup, "opened", true);
            compare(selection.popup.background.color, Qt.color("#171719"));
            selection.popup.close();
            findChild(panel, "destination").text = "C:/Downloads";
            const queue = findChild(panel, "queueDownloadButton");
            tryCompare(queue, "enabled", true);
            mouseClick(queue);
            tryCompare(test, "matches", [
                "https://open.spotify.com/track/AAAAAAAAAAAAAAAAAAAAAA",
                "https://open.spotify.com/track/BBBBBBBBBBBBBBBBBBBBBB"
            ]);
            compare(queued.length, 1);
            compare(queued[0].matchIds, ["fixture-match"]);
            compare(queued[0].start, false);

        }
    }
}
