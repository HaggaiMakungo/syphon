import QtQuick
import QtCore
import QtTest
import ".." as Arachne

Item {
    width: 720; height: 540
    Arachne.DownloadsPanel {
        id: panel
        anchors.fill: parent
        connected: true
        preferencesLocation: StandardPaths.writableLocation(StandardPaths.TempLocation) + "/syphon-navigation-" + Date.now() + ".ini"
        function openExternalPage(url) { test.opened = url; }
    }
    Arachne.FloatingTransfers {
        id: floating
        transfers: [{id:"transfer", filename:"Fixture.bin", state:"Downloading", total:100, received:25}]
    }
    SignalSpy { id: cancelSpy; target: floating; signalName: "cancelRequested" }
    SignalSpy { id: openSpy; target: floating; signalName: "mainWindowRequested" }
    TestCase {
        id: test
        name: "FloatingControls"
        when: windowShown
        property string opened: ""
        function visualChild(item, name) {
            if (item.objectName === name) return item;
            for (const child of item.children || []) {
                const result = visualChild(child, name);
                if (result) return result;
            }
            return null;
        }
        function test_originalPage() {
            panel.browserHandoff = {requestId:"fixture", url:"https://cdn.test/file.mp4", filename:"File.mp4", sourcePage:"https://site.test/watch/episode"};
            panel.openNewDownload();
            const dialog = findChild(panel,"downloadOptionsDialog");
            tryCompare(dialog,"opened",true);
            const button = findChild(panel,"openOriginalPageButton");
            verify(button !== null);
            tryCompare(button,"enabled",true);
            mouseClick(button);
            compare(opened,"https://site.test/watch/episode");
            panel.browserHandoff = null;
            findChild(panel,"source").text = "https://example.test/manual.zip";
            mouseClick(button);
            compare(opened,"https://example.test/manual.zip");
            findChild(panel,"source").text = "file:///C:/Windows";
            compare(button.enabled,false);
            dialog.close();
        }
        function test_sidebarControls() {
            floating.show();
            tryVerify(() => visualChild(floating.contentItem,"floatingCancelButton") !== null);
            const open = findChild(floating,"floatingOpenMainButton");
            const cancel = visualChild(floating.contentItem,"floatingCancelButton");
            verify(open !== null && cancel !== null);
            floating.expanded = false;
            tryCompare(cancel,"visible",true);
            mouseClick(open);
            compare(openSpy.count,1);
            mouseClick(cancel);
            compare(cancelSpy.count,1);
            compare(cancelSpy.signalArguments[0][0],"transfer");
            floating.transfers = [{id:"transfer",filename:"Fixture.bin",state:"Publishing"}];
            tryVerify(() => visualChild(floating.contentItem,"floatingCancelButton") !== null && !visualChild(floating.contentItem,"floatingCancelButton").enabled);
            floating.close();
        }
        function test_openDownloadsWithoutActiveTransfer() {
            const original = floating.transfers;
            floating.transfers = [];
            floating.show();
            const button = findChild(floating,"floatingOpenMainButton");
            verify(button !== null && button.visible && button.enabled);
            const count = openSpy.count;
            mouseClick(button);
            compare(openSpy.count,count+1);
            floating.close();
            floating.transfers = original;
            openSpy.clear();
        }
    }
}
