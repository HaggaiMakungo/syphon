pragma ComponentBehavior: Bound
import QtQuick
import QtTest
import ".." as Arachne

Item {
    id: fixture
    width: 600
    height: 480
    property var calls: []
    property int commits: 0

    Arachne.UpdateWindows {
        id: updates
        ownerWindow: fixture.Window.window
        useFloatingHost: false
        canInstall: false
        onInstallCommitted: fixture.commits++
        request: (method, path, body, reply) => {
            fixture.calls.push(path);
            if (path.startsWith("/updates?"))
                reply(true, {release: {tag: "v0.1.0-beta.22", installer: {name: "Syphon-Qt-Setup-0.1.0-beta.22-win-x64.exe"}}});
            else if (path === "/updates/download")
                reply(true, {stage: "ready", percent: 100});
            else
                reply(true, {});
        }
    }

    TestCase {
        name: "QtUpdates"
        when: windowShown

        function test_acceptedReleaseWaitsForIdleThenInstalls() {
            updates.check(true);
            tryCompare(updates, "visible", true);
            compare(updates.showRelease, true);
            compare(fixture.calls.length, 1);
            updates.startDownload();
            compare(updates.stage, "ready");
            verify(!fixture.calls.includes("/updates/install"));
            updates.canInstall = true;
            compare(fixture.calls[fixture.calls.length - 1], "/updates/install");
            compare(fixture.commits, 1);
            updates.close();
        }
    }
}
