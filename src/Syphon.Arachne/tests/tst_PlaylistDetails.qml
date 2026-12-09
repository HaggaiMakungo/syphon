import QtQuick
import QtCore
import QtTest
import ".." as Arachne

Item {
    width: 800; height: 600
    Arachne.DownloadsPanel {
        id: panel
        anchors.fill: parent
        connected: true
        preferencesLocation: StandardPaths.writableLocation(StandardPaths.TempLocation) + "/syphon-playlist-details-" + Date.now() + ".ini"
        function request(method, path, body, done) {
            test.requests.push(path);
            if (test.deferReplies) { test.replies.push(done); return; }
            if (path.endsWith("/items")) done(true, {items:test.items});
            else done(true, {retried:1,blocked:[]});
        }
    }
    TestCase {
        id: test
        name: "PlaylistDetails"
        when: windowShown
        property var requests: []
        property var items: []
        property bool deferReplies: false
        property var replies: []
        function init() {
            requests = [];
            deferReplies = false;
            replies = [];
            items = Array.from({length:610}, (_,i) => ({id:String(i),title:"Video " + (i+1),state:i===3?"Failed":"Completed",
                received:100,total:100,message:"",recovery:i===3?{summary:"The connection was interrupted.",nextStep:"Check your connection, then retry.",action:"retry"}:null}));
            panel.tasks = [{id:"playlist",filename:"Studio sessions",state:"Downloading",collection:true,failedTracks:1,collectionTracks:610,completedTracks:609}];
        }
        function cleanup() {
            const dialog = findChild(panel,"playlistDetailsDialog");
            if (dialog) dialog.close();
        }
        function test_reviewAndRetryOnlyFailed() {
            panel.showPlaylistDetails("playlist");
            const dialog = findChild(panel,"playlistDetailsDialog");
            tryCompare(dialog,"opened",true);
            compare(dialog.items.length,610);
            const list = findChild(dialog,"playlistItemsList");
            verify(list.contentHeight > list.height);
            verify(list.height > 250, "Playlist list should show several rows without scrolling");
            verify(findChild(dialog,"playlistItemsScrollbar").visible);
            mouseClick(findChild(dialog,"playlistFailedFilter"));
            tryCompare(list,"count",1);
            compare(dialog.filteredItems[0].title,"Video 4");
            mouseClick(findChild(dialog,"retryFailedItemsButton"));
            verify(requests.includes("/tasks/playlist/retry-failed"));
        }
        function test_removedGroupDoesNotShowStaleItems() {
            panel.showPlaylistDetails("playlist");
            const dialog = findChild(panel,"playlistDetailsDialog");
            tryCompare(dialog,"opened",true);
            panel.tasks = [];
            tryCompare(dialog,"groupAvailable",false);
            compare(findChild(dialog,"retryFailedItemsButton").enabled,false);
        }
        function test_retryFromQueueMenu() {
            mouseClick(findChild(panel,"downloadRowActions"));
            const menu = findChild(panel,"downloadRowMenu");
            tryCompare(menu,"opened",true);
            const retry = findChild(menu,"playlistRetryFailedButton");
            tryCompare(retry,"visible",true);
            verify(retry.enabled);
            waitForPolish(menu.contentItem);
            waitForRendering(retry);
            mouseClick(retry);
            tryVerify(() => requests.includes("/tasks/playlist/retry-failed"),5000,JSON.stringify(requests));
        }
        function test_completedPlaylistHasNoRetry() {
            items = items.map(item => Object.assign({},item,{state:"Completed",recovery:null}));
            panel.showPlaylistDetails("playlist");
            const dialog = findChild(panel,"playlistDetailsDialog");
            tryCompare(dialog,"opened",true);
            compare(dialog.failedCount,0);
            compare(findChild(dialog,"retryFailedItemsButton").enabled,false);
            mouseClick(findChild(dialog,"playlistFailedFilter"));
            tryCompare(findChild(dialog,"playlistItemsList"),"count",0);
        }
        function test_oldResponseCannotReplaceNewSelection() {
            deferReplies = true;
            panel.tasks = panel.tasks.concat([{id:"second",filename:"Another playlist",state:"Paused",collection:true,received:0,collectionTracks:1,completedTracks:0}]);
            panel.showPlaylistDetails("playlist");
            const dialog = findChild(panel,"playlistDetailsDialog");
            tryCompare(dialog,"opened",true);
            const firstReply = replies[0];
            panel.showPlaylistDetails("second");
            compare(replies.length,2);
            replies[1](true,{items:[{id:"new",title:"New item",state:"Paused"}]});
            firstReply(true,{items:[{id:"old",title:"Old item",state:"Completed"}]});
            compare(dialog.items[0].id,"new");
            compare(dialog.groupId,"second");
        }
        function test_refreshPreservesScrollAndShowsErrors() {
            panel.showPlaylistDetails("playlist");
            const dialog = findChild(panel,"playlistDetailsDialog");
            tryCompare(dialog,"opened",true);
            const list = findChild(dialog,"playlistItemsList");
            waitForPolish(list);
            list.contentY = 1600;
            dialog.reload();
            tryCompare(list,"contentY",1600);
            deferReplies = true;
            dialog.reload();
            replies[0](false,{});
            verify(dialog.errorText.includes("could not be refreshed"));
            compare(dialog.items.length,610);
        }
        function test_failureUsesRecoveryInstructions() {
            panel.hasTaskSnapshot = true;
            panel.tasks = [{id:"failure",filename:"File.bin",state:"Downloading",received:0,total:100}];
            panel.applyRefresh(true,[{id:"failure",filename:"File.bin",state:"Failed",message:"raw error",received:0,total:100,
                recovery:{summary:"The destination disk is full.",nextStep:"Free space on the destination drive, then retry.",action:"retry"}}]);
            const failure = findChild(panel,"transferFailureDialog");
            tryCompare(failure,"visible",true);
            verify(failure.message.includes("Free space"));
            verify(!failure.message.includes("raw error"));
            failure.close();
        }
    }
}
