pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import QtQuick.Window

import QtCore
import QtQuick.Dialogs as Native

ColumnLayout {
    id: panel
    readonly property real dialogWidthLimit: Math.min(Screen.width, Screen.desktopAvailableWidth) - 24
    readonly property real dialogHeightLimit: Math.min(Screen.height, Screen.desktopAvailableHeight) - 24
    FontLoader { id: dialogBodyFont; source: "assets/chivo.ttf" }
    FontLoader { id: dialogHeadingFont; source: "assets/zalandosansexpanded.ttf" }

    component AlignedDownloadDialog: FloatingDialog {
        id: styledDialog
        ownerWindow: panel.Window.window
        focus: true
        font.family: dialogBodyFont.name
        font.pixelSize: 13
        padding: 14
        background: ArachneSurface {}
        header: Item {
            WindowDragArea { anchors.fill: parent; anchors.rightMargin: 56 }
            implicitHeight: 48
            Rectangle {
                anchors.bottom: parent.bottom
                width: parent.width
                height: 1
                color: "#18ffffff"
            }
            RowLayout {
                anchors.fill: parent
                anchors.leftMargin: 14
                anchors.rightMargin: 14
                Label {
                    Layout.fillWidth: true
                    text: styledDialog.title
                    color: "#eeeaf2"
                    font.family: styledDialog.font.family
                    font.pixelSize: styledDialog.font.pixelSize
                    font.weight: Font.DemiBold
                }
                WeaveButton {
                    Layout.preferredWidth: 30
                    Layout.preferredHeight: 30
                    compact: true
                    text: qsTr("Close")
                    iconSource: "assets/close.svg"
                    enabled: !panel.busy
                    onClicked: styledDialog.close()
                }
            }
        }
    }

    component WovenField: TextField {
        id: field
        color: "#eeeaf2"
        placeholderTextColor: "#b6afbf"
        background: WeaveWell {
            anchors.fill: parent
            radius: 8
            border.color: field.activeFocus ? "#c2baff" : "#1cffffff"
        }
    }

    component AlignedCheck: CheckBox {
        id: check
        property bool indicatorOnLeft: false
        Layout.fillWidth: true
        padding: 7
        indicator: Rectangle {
            x: check.indicatorOnLeft ? check.leftPadding : check.width - check.rightPadding - width
            y: (check.height - height) / 2
            width: 16
            height: 16
            radius: 3
            color: check.checked ? "#8f85f0" : "#232227"
            border.color: "#8f85f0"
            Text {
                anchors.centerIn: parent
                visible: check.checked
                text: "✓"
                color: "#171719"
            }
        }
        contentItem: Text {
            text: check.text
            font: check.font
            color: "#eeeaf2"
            leftPadding: check.indicatorOnLeft ? check.indicator.width + check.spacing : 0
            rightPadding: check.indicatorOnLeft ? 0 : check.indicator.width + check.spacing
            wrapMode: Text.WordWrap
            verticalAlignment: Text.AlignVCenter
        }
        background: Rectangle {
            color: "transparent"
            radius: 5
            border.color: check.visualFocus ? "#c2baff" : "transparent"
            Rectangle {
                anchors.bottom: parent.bottom
                width: parent.width
                height: 1
                color: "#22ffffff"
            }
        }
    }

    component DuplicateOption: RadioButton {
        id: option
        required property string detail
        Layout.fillWidth: true
        implicitHeight: Math.max(57, contentItem.implicitHeight + topPadding + bottomPadding)
        padding: 9
        leftPadding: 31
        Accessible.description: detail
        indicator: Rectangle {
            x: 9
            y: (option.height - height) / 2
            width: 13
            height: 13
            radius: width / 2
            color: "#29282d"
            border.color: option.checked ? "#a998f4" : "#77737d"
            Rectangle {
                anchors.centerIn: parent
                width: 7
                height: width
                radius: width / 2
                color: "#a998f4"
                visible: option.checked
            }
        }
        contentItem: ColumnLayout {
            spacing: 3
            opacity: option.enabled ? 1 : 0.62
            Label {
                Layout.fillWidth: true
                text: option.text
                font.family: option.font.family
                font.pixelSize: option.font.pixelSize
                font.weight: Font.DemiBold
                color: "#eeeaf2"
                wrapMode: Text.Wrap
                Accessible.ignored: true
            }
            Label {
                Layout.fillWidth: true
                text: option.detail
                font.pixelSize: 11
                color: "#c5bdce"
                wrapMode: Text.Wrap
                Accessible.ignored: true
            }
        }
        background: Rectangle {
            radius: 8
            color: option.hovered ? "#242327" : "transparent"
            gradient: option.checked ? selectionFill : null
            border.color: option.visualFocus ? "#c2baff" : option.checked ? "#26ffffff" : "transparent"
            Gradient {
                id: selectionFill
                GradientStop { position: 0; color: "#3a3743" }
                GradientStop { position: 1; color: "#2b2932" }
            }
        }
    }

    component DuplicateAction: WeaveButton {
        id: action
        property bool primary: false
        implicitWidth: 94
        implicitHeight: 38
        background: WeaveWell {
            radius: 8
            Rectangle {
                anchors.fill: parent
                anchors.margins: 4
                radius: 5
                color: action.primary && action.enabled ? "#463d65" : "#26252a"
                border.color: action.visualFocus ? "#c2baff" : "transparent"
            }
        }
    }

    property string query: ""
    readonly property string normalizedQuery: query.trim().toLowerCase()
    property string filter: "All downloads"
    signal resetFiltersRequested()
    readonly property var args: Qt.application.arguments
    readonly property string endpoint: args.length >= 3 && args[args.length - 3].startsWith("http://127.0.0.1:") ? args[args.length - 3] : ""
    property var tasks: []
    property var pendingCompletions: []
    property var pendingFailures: []
    property bool connected: false
    property bool busy: false
    property bool polling: false
    property bool hasTaskSnapshot: false
    property bool floatingTransfersVisible: false
    signal floatingTransfersRequested()
    property string errorText: ""
    readonly property bool modalOpen: dialog.visible || duplicate.visible || restart.visible || removal.visible || completion.visible || refreshLink.visible || pauseWarning.visible || transferFailure.visible || playlistDetails.visible

    function chooseDownloadFolder(folder: string, updateDefault: bool) {
        let path = folder.trim();
        const windows = Qt.platform.os === "windows";
        if (windows)
            path = path.replace(/\\/g, "/");
        const drive = windows && /^[A-Za-z]:\//.test(path);
        const encoded = path.split("/").map((part, index) =>
            drive && index === 0 ? part : encodeURIComponent(part)).join("/");
        picker.updateDefault = updateDefault;
        picker.currentFolder = drive ? "file:///" + encoded
            : windows && path.startsWith("//") ? "file:" + encoded
            : path.startsWith("/") ? "file://" + encoded : "";
        picker.open();
    }

    Native.FolderDialog {
        id: picker
        title: qsTr("Select download folder")
        property bool updateDefault: false
        onAccepted: {
            const path = decodeURIComponent(selectedFolder.toString().replace(/^file:\/\//, ""));
            const folder = Qt.platform.os === "windows" && /^\/[A-Za-z]:/.test(path) ? path.slice(1)
                : path.startsWith("/") ? path : "//" + path;
            if (updateDefault)
                panel.savedDownloadFolder = folder;
            else
                destination.text = folder;
        }
    }

    signal windowRestoreRequested()
    signal setupShutdownRequested()
    property var browserHandoff: null
    function webPageUrl(value: var): string {
        const text = String(value || "").trim();
        const match = /^https?:\/\/([^\s/?#]+)(?:[/?#]|$)/i.exec(text);
        return match && !match[1].includes("@") ? text : "";
    }
    function openExternalPage(url: string) {
        const target = webPageUrl(url);
        if (target)
            Qt.openUrlExternally(target);
    }
    property bool checkingBrowser: false

    function checkBrowserHandoff() {
        if (checkingBrowser || busy || modalOpen || browserHandoff)
            return;
        checkingBrowser = true;
        request("GET", "/browser/pending", null, (ok, data) => {
            checkingBrowser = false;
            if (!ok || !data.length || busy || modalOpen)
                return;
            browserHandoff = data[0];
            openNewDownload();
            source.text = browserHandoff.url;
            filename.text = browserHandoff.filename;
        });
    }

    function openNewDownload() {
        if (!connected || busy || modalOpen)
            return;
        errorText = "";
        dialog.spotifyMode = false;
        dialog.resetSpotify();
        source.clear();
        filename.clear();
        dialog.suggestedName = "";
        single.checked = preferSingleConnection;
        destination.text = savedDownloadFolder || defaultDownloadFolder;
        rememberFolder.checked = preferences.downloadFolder !== "";
        videoNameLookup.edited = false;
        dialog.present();
    }

    property url preferencesLocation: StandardPaths.writableLocation(StandardPaths.AppConfigLocation) + "/syphon-arachne.ini"
    property alias duplicatePreference: preferences.duplicateChoice
    property alias savedDownloadFolder: preferences.downloadFolder
    property alias preferSingleConnection: preferences.singleConnection
    property alias showCompletionDialogs: preferences.showCompletionDialogs
    onShowCompletionDialogsChanged: {
        if (!showCompletionDialogs)
            pendingCompletions = [];
    }
    readonly property string defaultDownloadFolder: StandardPaths.writableLocation(StandardPaths.DownloadLocation)



    Settings {

        id: preferences

        category: "Arachne/Downloads"

        location: panel.preferencesLocation

        property string duplicateChoice: ""
        property string downloadFolder: ""
        property bool singleConnection: false
        property bool showCompletionDialogs: true
        property bool skipPauseWarning: false

    }

    function request(method: string, path: string, body: var, done: var) {
        const xhr = new XMLHttpRequest(); // qmllint disable unqualified
        xhr.open(method, endpoint + path);
        xhr.setRequestHeader("Authorization", "Bearer " + args[args.length - 1]);
        xhr.onreadystatechange = function () {
            if (xhr.readyState !== XMLHttpRequest.DONE)
                return;
            let data = {};
            try {
                if (xhr.responseText)
                    data = JSON.parse(xhr.responseText);
            } catch (_) {}
            done(xhr.status >= 200 && xhr.status < 300, data);
        };
        if (body)
            xhr.setRequestHeader("Content-Type", "application/json");
        xhr.send(body ? JSON.stringify(body) : null);
    }

    function refresh() {
        if (polling || !endpoint)
            return;
        polling = true;
        request("POST", "/window/activation", null, (ok, data) => {
            if (!ok)
                return;
            if (data.closeForSetup)
                setupShutdownRequested();
            else if (data.restore)
                windowRestoreRequested();
        });
        request("GET", "/tasks", null, (ok, data) => {
            polling = false;
            applyRefresh(ok, data);
        });
    }

    function formatTransferBytes(bytes: real): string {
        if (bytes >= 1073741824)
            return (bytes / 1073741824).toFixed(2) + " GiB";
        if (bytes >= 1048576)
            return (bytes / 1048576).toFixed(1) + " MiB";
        if (bytes >= 1024)
            return (bytes / 1024).toFixed(1) + " KiB";
        return Math.round(bytes) + " B";
    }

    function applyRefresh(ok: bool, data: var) {
        if (ok) {
            const previousListContentY = list.contentY;
            const available = new Map(data.filter(task => task.completedFile || task.unmatched?.length).map(task => [task.id, task]));
            pendingCompletions = pendingCompletions.map(task => available.get(task.id)).filter(task => task);
            const previous = new Map(tasks.map(task => [task.id, task]));
            const readyForReview = task => task?.unmatched?.length &&
                ["Completed", "Failed", "Paused", "Cancelled"].includes(task.state);
            pendingCompletions = pendingCompletions.concat(data.filter(task => {
                const prior = previous.get(task.id);
                if (pendingCompletions.some(pending => pending.id === task.id) ||
                        (completion.visible && completion.task?.id === task.id))
                    return false;
                if (readyForReview(task))
                    return !readyForReview(prior) || task.unmatched.some(title => !prior.unmatched.includes(title));
                return hasTaskSnapshot && showCompletionDialogs && task.completedFile && !prior?.completedFile;
            }));
            pendingFailures = pendingFailures.filter(id => data.some(task => task.id === id && task.state === "Failed"));
            if (hasTaskSnapshot) {
                pendingFailures = pendingFailures.concat(data.filter(task => task.state === "Failed"
                    && !task.needsFreshBrowserLink && !task.unmatched?.length
                    && previous.has(task.id) && previous.get(task.id).state !== "Failed").map(task => task.id));
            }
            tasks = data;
            Qt.callLater(() => {
                list.contentY = Math.min(previousListContentY,
                    Math.max(0, list.contentHeight - list.height));
            });
            hasTaskSnapshot = true;
            if (completion.visible && completion.task) {
                const current = available.get(completion.task.id);
                if (current)
                    completion.task = current;
                else
                    completion.close();
            }
            showNextCompletion();
        }
        connected = ok;
        if (ok && endpoint)
            checkBrowserHandoff();
    }

    property var promptedLinkFailures: ({})

    function showNextCompletion() {
        if (modalOpen)
            return;
        for (const task of tasks) {
            if (!task.needsFreshBrowserLink)
                delete promptedLinkFailures[task.id];
        }
        const rejected = tasks.find(task => task.needsFreshBrowserLink && !promptedLinkFailures[task.id]);
        if (rejected) {
            promptedLinkFailures[rejected.id] = true;
            refreshLink.filename = rejected.filename;
            refreshLink.present();
            return;
        }
        if (!pendingCompletions.length) {
            if (pendingFailures.length) {
                const [id, ...remaining] = pendingFailures;
                pendingFailures = remaining;
                const task = tasks.find(item => item.id === id && item.state === "Failed");
                if (task) {
                    transferFailure.task = task;
                    transferFailure.present();
                }
            }
            return;
        }
        const [next, ...remaining] = pendingCompletions;
        pendingCompletions = remaining;
        completion.showTask(next);
    }

    TransferDecision {
        id: transferFailure
        objectName: "transferFailureDialog"
        property var task: null
        ownerWindow: panel.Window.window
        title: qsTr("Download failed")
        message: task ? task.filename + "\n\n" + (task.collection
            ? qsTr("Some playlist items could not finish. Review the failed items for their next steps. Completed items stay saved.")
            : task.recovery ? task.recovery.summary + "\n\n" + task.recovery.nextStep
            : task.message || qsTr("Syphon couldn’t finish this download. Check the source and destination, then retry.")) : ""
        secondaryLabel: qsTr("Dismiss")
        primaryLabel: task?.collection ? qsTr("Review items") : task?.recovery?.action === "source" ? qsTr("Source help")
            : task?.recovery?.action === "none" ? qsTr("Close") : task?.restartRequired ? qsTr("Restart") : qsTr("Retry")
        onDecided: (retry, remember) => {
            if (!retry) return;
            if (task.collection) Qt.callLater(() => panel.showPlaylistDetails(task.id));
            else if (task.recovery?.action === "source") Qt.callLater(() => {
                refreshLink.filename = task.filename;
                refreshLink.present();
            });
            else if (task.recovery?.action !== "none") panel.command("/tasks/" + task.id + "/retry-failed", null, data => {
                if (data.blocked?.length) panel.errorText = data.blocked[0].message;
            });
        }
        onClosed: Qt.callLater(panel.showNextCompletion)
    }

    function showPlaylistDetails(id, retry = false) {
        playlistDetails.openGroup(id, retry);
    }
    PlaylistDetailsDialog {
        id: playlistDetails
        ownerWindow: panel.Window.window
        group: panel.tasks.find(task => task.id === groupId) ?? null
        sendRequest: (method, path, body, done) => panel.request(method, path, body, done)
        commandsAvailable: panel.connected && !panel.busy
        onTransfersChanged: panel.refresh()
        onClosed: Qt.callLater(panel.showNextCompletion)
    }

    function pauseTransfers(selected: var) {
        if (!connected || busy || !selected.length || pauseWarning.visible)
            return;
        const ids = selected.map(task => task.id);
        if (!preferences.skipPauseWarning && selected.some(task => task.pauseLosesProgress)) {
            pauseWarning.taskIds = ids;
            pauseWarning.present();
        } else {
            performPause(ids);
        }
    }

    function performPause(ids: var) {
        if (!connected || busy)
            return;
        busy = true;
        errorText = "";
        let pending = ids.length;
        for (const id of ids) {
            request("POST", "/tasks/" + id + "/pause", null, (ok, data) => {
                if (!ok)
                    errorText = data.error || qsTr("Syphon could not pause a transfer.");
                if (--pending === 0) {
                    busy = false;
                    refresh();
                }
            });
        }
    }

    TransferDecision {
        id: pauseWarning
        objectName: "pauseWarning"
        property var taskIds: []
        ownerWindow: panel.Window.window
        title: qsTr("Pause download?")
        message: qsTr("At least one download can’t resume from where it stopped. If you pause now, it may need to start over. Are you sure you want to pause?")
        rememberLabel: qsTr("Never show this again")
        primaryLabel: qsTr("Pause")
        onDecided: (pause, remember) => {
            if (pause) {
                if (remember)
                    preferences.skipPauseWarning = true;
                panel.performPause(taskIds);
            }
        }
        onClosed: panel.showNextCompletion()
    }

    function command(path: string, body: var, done: var, conflict: var) {
        if (!connected || busy)
            return;
        busy = true;
        errorText = "";
        request("POST", path, body, (ok, data) => {
            busy = false;
            if (data.duplicate && conflict) {
                conflict(data);
                return;
            }
            if (!ok)
                errorText = data.error || "Syphon could not complete the request.";
            if (ok && done)
                done(data);
            refresh();
        });
    }

    Timer {
        interval: 500
        running: panel.endpoint !== ""
        repeat: true
        triggeredOnStart: true
        onTriggered: panel.refresh()
    }

    function openRowActions(task, source, x, y) {
        actionMenu.taskId = task.id;
        const position = source.mapToItem(actionMenu.parent, x, y);
        actionMenu.popup(actionMenu.parent, position.x, position.y);
    }

    Menu {
        id: actionMenu
        objectName: "downloadRowMenu"
        popupType: Popup.Item
        property string taskId: ""
        readonly property var task: panel.tasks.find(download => download.id === taskId) ?? {}
        parent: Overlay.overlay
        width: 143
        onTaskChanged: if (!task.id && visible) close()
        padding: 5
        spacing: 2
        background: ArachneWovenWell { radius: 12 }
        component RowAction: WeaveMenuItem {
            font.family: dialogBodyFont.name
        }
        RowAction {
            objectName: "completedDetailsButton"
            text: actionMenu.task.unmatched?.length ? "Review tracks" : "Details"
            visible: !!actionMenu.task.completedFile || !!actionMenu.task.unmatched?.length
            height: visible ? implicitHeight : 0
            onTriggered: {
                const task = actionMenu.task;
                Qt.callLater(() => completion.showTask(task));
            }
        }
        RowAction {
            readonly property bool pausable: ["Queued", "Starting", "Downloading", "RetryWaiting", "Assembling"].includes(actionMenu.task.state)
            visible: pausable || (["Paused", "Failed", "Cancelled"].includes(actionMenu.task.state) && !actionMenu.task.restartRequired)
            height: visible ? implicitHeight : 0
            enabled: panel.connected && !panel.busy
            text: pausable ? "Pause" : "Resume"
            onTriggered: {
                const id = actionMenu.task.id;
                if (!pausable)
                    delete panel.promptedLinkFailures[id];
                if (pausable) {
                    const task = actionMenu.task;
                    Qt.callLater(() => panel.pauseTransfers([task]));
                } else {
                    panel.command("/tasks/" + id + "/resume", null, null);
                }
            }
        }
        RowAction {
            objectName: "restartDownloadButton"
            text: "Restart"
            visible: ["Paused", "Failed", "Cancelled"].includes(actionMenu.task.state)
            height: visible ? implicitHeight : 0
            enabled: panel.connected && !panel.busy
            onTriggered: {
                const task = actionMenu.task;
                Qt.callLater(() => {
                    restart.task = task;
                    restart.present();
                });
            }
        }
        RowAction {
            objectName: "openDownloadSourcePageButton"
            text: qsTr("Open original page")
            visible: panel.webPageUrl(actionMenu.task.sourcePage) !== ""
            height: visible ? implicitHeight : 0
            onTriggered: panel.openExternalPage(actionMenu.task.sourcePage)
        }
        RowAction {
            objectName: "playlistDetailsButton"
            text: qsTr("Playlist items")
            visible: !!actionMenu.task.collection
            height: visible ? implicitHeight : 0
            onTriggered: { const id = actionMenu.task.id; Qt.callLater(() => panel.showPlaylistDetails(id)); }
        }
        RowAction {
            objectName: "playlistRetryFailedButton"
            text: qsTr("Retry failed items")
            visible: !!actionMenu.task.collection && actionMenu.task.failedTracks > 0
            height: visible ? implicitHeight : 0
            enabled: panel.connected && !panel.busy
            onTriggered: {
                const id = actionMenu.task.id;
                Qt.callLater(() => panel.showPlaylistDetails(id, true));
            }
        }
        MenuSeparator {
            visible: !!actionMenu.task.collection || !!actionMenu.task.completedFile || !!actionMenu.task.unmatched?.length
                || ["Queued", "Starting", "Downloading", "RetryWaiting", "Assembling", "Paused", "Failed", "Cancelled"].includes(actionMenu.task.state)
            height: visible ? implicitHeight : 0
            contentItem: Rectangle {
                implicitHeight: 1
                color: "#30ffffff"
            }
        }
        RowAction {
            objectName: "removeDownloadButton"
            text: "Remove"
            enabled: panel.connected && !panel.busy && actionMenu.task.state !== "Publishing"
            onTriggered: {
                panel.errorText = "";
                removal.task = actionMenu.task;
                deletePartial.checked = false;
                removal.present();
            }
        }
    }

    ListView {
        id: list
        objectName: "downloadsList"
        Layout.fillWidth: true
        Layout.fillHeight: true
        clip: true
        spacing: 8
        model: panel.tasks.filter(task => task.filename.toLowerCase().includes(panel.normalizedQuery) && (panel.filter === "All downloads" || (panel.filter === "Active" ? ["Queued", "Starting", "Downloading", "RetryWaiting", "Assembling", "Publishing"].includes(task.state) : panel.filter === task.state)))
        ScrollBar.vertical: WeaveScrollBar {
            visible: list.visible && list.contentHeight > list.height + 0.5
        }
        delegate: Rectangle {
            id: row
            radius: 12
            color: "#18171b"
            border.color: ListView.isCurrentItem ? "#a69aef" : "transparent"
            clip: true
            readonly property bool moving: ["Starting", "Downloading", "Publishing", "Assembling"].includes(modelData.state)
            readonly property real denominator: modelData.collectionTracks || modelData.total || modelData.estimatedTotal || 0
            readonly property real numerator: modelData.collection ? modelData.completedTracks : modelData.received
            readonly property real fraction: denominator > 0 ? Math.max(0, Math.min(1, numerator / denominator)) : 0
            readonly property bool showFill: moving || modelData.state === "Paused"
            Rectangle {
                x: 5
                y: 5
                height: parent.height - 10
                width: Math.max(0, (parent.width - 10) * row.fraction)
                radius: 8
                visible: row.showFill
                gradient: Gradient {
                    GradientStop {
                        position: 0
                        color: row.modelData.state === "Paused" ? "#27262d" : Qt.tint("#18171b", Qt.rgba(143/255, 133/255, 240/255, 0.20 + 0.80 * Math.pow(row.fraction, 2)))
                    }
                    GradientStop {
                        position: 1
                        color: row.modelData.state === "Paused" ? "#27262d" : Qt.tint("#18171b", Qt.rgba(143/255, 133/255, 240/255, 0.16 + 0.84 * Math.pow(row.fraction, 2)))
                    }
                }
                Behavior on width { NumberAnimation { duration: 180 } }
            }
            required property var modelData
            width: ListView.view.width - 16
            height: Math.max(70, rowContent.implicitHeight + 20)
            RowLayout {
                id: rowContent
                anchors.fill: parent
                anchors.leftMargin: 16
                anchors.rightMargin: 16
                anchors.topMargin: 10
                anchors.bottomMargin: 10
                ColumnLayout {
                    Layout.fillWidth: true
                    Label {
                        text: row.modelData.filename
                        font.weight: Font.DemiBold
                        color: row.moving && row.fraction >= 0.75 ? "#141124" : "#eeeaf2"
                        Layout.fillWidth: true
                        elide: Text.ElideRight
                    }
                    Label {
                        text: row.modelData.state + (row.modelData.message ? " · " + row.modelData.message : "")
                        color: row.moving && row.fraction >= 0.75 ? "#141124" : "#b6afbf"
                        Layout.fillWidth: true
                        elide: Text.ElideRight
                    }
                    Label {
                        visible: !!row.modelData.mediaFormat && row.modelData.state === "Downloading" && (row.modelData.received > 0 || row.modelData.estimatedTotal > 0)
                        text: panel.formatTransferBytes(row.modelData.received)
                            + (row.modelData.estimatedTotal > row.modelData.received
                                ? " / ~" + panel.formatTransferBytes(row.modelData.estimatedTotal) : "")
                            + (row.modelData.bytesPerSecond > 0
                                ? " · " + panel.formatTransferBytes(row.modelData.bytesPerSecond) + "/s" : "")
                        color: row.moving && row.fraction >= 0.75 ? "#141124" : "#b6afbf"
                        Layout.fillWidth: true
                    }
                    TransferActivityBar {
                        Layout.fillWidth: true
                        visible: row.moving && row.denominator <= 0
                    }
                }
                Label {
                    visible: row.showFill && row.denominator > 0
                    text: (row.modelData.total || row.modelData.collection ? "" : "~") + Math.floor(row.fraction * 100) + "%"
                    color: "#c2baff"
                }
                WeaveButton {
                    id: rowActions
                    objectName: "downloadRowActions"
                    readonly property Menu actionsMenu: actionMenu
                    text: qsTr("Download actions")
                    width: 32
                    Layout.preferredWidth: width
                    Layout.preferredHeight: 32
                    flush: true
                    contentItem: Text {
                        text: "⋯"
                        color: rowActions.enabled ? "#eeeaf2" : "#b6afbf"
                        font.pixelSize: 20
                        horizontalAlignment: Text.AlignHCenter
                        verticalAlignment: Text.AlignVCenter
                    }
                    onClicked: {
                        list.currentIndex = row.index;
                        panel.openRowActions(row.modelData, rowActions, width - actionMenu.width, height);
                    }
                }
            }
            TapHandler {
                acceptedButtons: Qt.RightButton
                onTapped: (point) => {
                    list.currentIndex = row.index;
                    panel.openRowActions(row.modelData, row, point.position.x, point.position.y);
                }
            }
            required property int index

        }
        ColumnLayout {
            anchors.centerIn: parent
            visible: list.count === 0
            Label {
                Layout.alignment: Qt.AlignHCenter
                color: "#eeeaf2"
                font.weight: Font.DemiBold
                text: !panel.connected ? qsTr("Engine disconnected") : panel.tasks.length ? qsTr("No matching downloads") : qsTr("No downloads yet")
            }
            Label {
                Layout.alignment: Qt.AlignHCenter
                visible: panel.connected
                color: "#b6afbf"
                text: panel.tasks.length ? qsTr("Try a different filename or clear your search and filter.") : qsTr("Add a link to start your first download.")
            }
            WeaveButton {
                objectName: "resetDownloadFilters"
                visible: panel.connected && (panel.normalizedQuery !== "" || panel.filter !== "All downloads")
                Layout.alignment: Qt.AlignHCenter
                text: qsTr("Reset search and filters")
                onClicked: panel.resetFiltersRequested()
            }
            WeaveButton {
                visible: panel.connected && panel.tasks.length === 0
                    && panel.normalizedQuery === "" && panel.filter === "All downloads"
                enabled: !panel.busy
                Layout.alignment: Qt.AlignHCenter
                text: qsTr("Add download")
                onClicked: panel.openNewDownload()
            }
        }
    }

    Label {
        visible: !dialog.visible && panel.errorText !== ""
        text: panel.errorText
        color: "#ffb8c2"
        Layout.fillWidth: true
        wrapMode: Text.WordWrap
    }

    Item {
        Layout.fillWidth: true
        Layout.preferredHeight: 40
        ArachneWovenWell { anchors.fill: parent; radius: 12 }
        RowLayout {
            anchors.fill: parent
            anchors.margins: 4
            WeaveButton {
                id: newDownloadButton
                objectName: "newDownloadButton"
                text: "+ Add download"
                Accessible.name: "Add download"
                contentItem: Text {
                    text: "+  Add download"
                    color: "#c2baff"
                    font: newDownloadButton.font
                    horizontalAlignment: Text.AlignHCenter
                    verticalAlignment: Text.AlignVCenter
                }
                Layout.preferredHeight: 32
                enabled: panel.connected && !panel.busy
                onClicked: panel.openNewDownload()
            }
            Item {
                Layout.fillWidth: true
            }
            WeaveButton {
                objectName: "toggleFloatingTransfers"
                Layout.preferredHeight: 32
                iconSource: "assets/transfer-expand.svg"
                selected: panel.floatingTransfersVisible
                text: panel.floatingTransfersVisible ? qsTr("Hide floating transfers") : qsTr("Show floating transfers")
                onClicked: panel.floatingTransfersRequested()
            }
            Rectangle {
                Layout.preferredWidth: statusText.implicitWidth + 24
                Layout.preferredHeight: Math.max(32, countLabel.implicitHeight + 14)
                radius: 6
                color: "#242129"

                Row {
                    id: statusText
                    spacing: 7
                    anchors.centerIn: parent
                    Label {
                        id: countLabel
                        objectName: "downloadCount"
                        text: !panel.connected ? qsTr("Engine disconnected")
                            : panel.tasks.length === 1
                                ? (list.count === 1 ? qsTr("1 download") : qsTr("0 of 1 download"))
                                : (list.count === panel.tasks.length
                                    ? qsTr("%1 downloads").arg(list.count)
                                    : qsTr("%1 of %2 downloads").arg(list.count).arg(panel.tasks.length))
                        color: "#b6afbf"
                    }
                    Label {
                        readonly property var active: panel.tasks.filter(task => task.bytesPerSecond > 0 && task.state === "Downloading")
                        visible: panel.connected && active.length > 0
                        text: qsTr("· %1 active · %2/s").arg(active.length).arg(
                            panel.formatTransferBytes(active.reduce((total, task) => total + task.bytesPerSecond, 0)))
                        color: "#c2baff"
                    }
                }
            }
        }
    }

    Item {
        visible: false
        AlignedDownloadDialog {
            id: removal
            objectName: "removeDownloadDialog"
            anchors.centerIn: parent
            width: Math.min(panel.dialogWidthLimit, 520)
            title: "Remove download"
            modal: true
            palette.windowText: "#eeeaf2"
            property var task: null
            readonly property bool completed: task?.state === "Completed"
            readonly property real totalBytes: task?.total || task?.estimatedTotal || 0
            readonly property real progress: totalBytes > 0 ? Math.min(1, Math.max(0, (task?.received ?? 0) / totalBytes)) : 0
            closePolicy: panel.busy ? Popup.NoAutoClose : Popup.CloseOnEscape
            onClosed: {
                panel.errorText = "";
                panel.showNextCompletion();
            }
            contentItem: ColumnLayout {
                spacing: 12
                Label {
                    text: qsTr("Remove this download from the list?")
                    color: "#eeeaf2"
                    font.family: dialogHeadingFont.name
                    font.pixelSize: 15
                    font.bold: true
                    wrapMode: Text.Wrap
                    Layout.fillWidth: true
                }
                Label {
                    text: "Completed files will stay where you saved them."
                    color: "#b6afbf"
                    wrapMode: Text.WordWrap
                    Layout.fillWidth: true
                }
                Frame {
                    Layout.fillWidth: true
                    padding: 11
                    background: Rectangle { radius: 11; color: "#222027"; border.color: "#20ffffff" }
                    contentItem: ColumnLayout {
                        spacing: 7
                        RowLayout {
                            spacing: 10
                            Rectangle {
                                Layout.preferredWidth: 34
                                Layout.preferredHeight: 34
                                radius: 8
                                color: "#343040"
                                Image { anchors.centerIn: parent; width: 19; height: 19; source: "assets/download-document.svg" }
                            }
                            ColumnLayout {
                                Layout.fillWidth: true
                                spacing: 3
                                Label {
                                    Layout.fillWidth: true
                                    text: removal.task?.filename ?? ""
                                    font.bold: true
                                    color: "#eeeaf2"
                                    elide: Text.ElideRight
                                }
                                Label {
                                    text: removal.completed ? qsTr("Completed") : qsTr("Unfinished")
                                    color: "#c5bdce"
                                    font.pixelSize: 11
                                }
                            }
                            ColumnLayout {
                                visible: !removal.completed && removal.totalBytes > 0
                                Layout.preferredWidth: 62
                                Layout.maximumWidth: 62
                                spacing: 4
                                Label {
                                    Layout.alignment: Qt.AlignRight
                                    text: qsTr("%1%").arg(Math.round(removal.progress * 100))
                                    color: "#d7cbff"
                                    font.pixelSize: 11
                                }
                                Rectangle {
                                    Layout.fillWidth: true
                                    Layout.preferredHeight: 4
                                    radius: 2
                                    color: "#171719"
                                    Rectangle { width: parent.width * removal.progress; height: parent.height; radius: 2; color: "#a998f4" }
                                }
                            }
                        }
                        Rectangle {
                            visible: !removal.completed
                            Layout.fillWidth: true
                            Layout.preferredHeight: 1
                            color: "#20ffffff"
                        }
                        AlignedCheck {
                            id: deletePartial
                            objectName: "deleteUnfinishedData"
                            text: qsTr("Also delete unfinished data")
                            indicatorOnLeft: true
                            padding: 0
                            background: Rectangle { radius: 5; color: "transparent"; border.color: deletePartial.visualFocus ? "#8f85f0" : "transparent" }
                            visible: !removal.completed
                            enabled: !panel.busy
                        }
                        Label {
                            visible: !removal.completed
                            text: qsTr("Removal clears resume history. Keeping unfinished data leaves it on disk.")
                            color: "#c5bdce"
                            font.pixelSize: 11
                            wrapMode: Text.Wrap
                            Layout.fillWidth: true
                        }
                    }
                }
                Label {
                    visible: text !== ""
                    text: panel.errorText
                    color: "#ffb8c2"
                    wrapMode: Text.Wrap
                    Layout.fillWidth: true
                }
                RowLayout {
                    Layout.fillWidth: true
                    WeaveButton {
                        objectName: "keepDownloadButton"
                        text: "Keep download"
                        enabled: !panel.busy
                        onClicked: removal.close()
                    }
                    Item { Layout.fillWidth: true }
                    WeaveButton {
                        objectName: "confirmRemovalButton"
                        text: "Remove"
                        background: Rectangle {
                            radius: 8
                            color: "#37282e"
                        }
                        enabled: panel.connected && !panel.busy
                        onClicked: panel.command("/tasks/" + removal.task.id + "/remove",
                            {deletePartial: deletePartial.visible && deletePartial.checked}, () => removal.close())
                    }
                }
            }
        }
        RefreshExpiredLinkDialog {
            id: refreshLink
            ownerWindow: panel.Window.window
        }
        AlignedDownloadDialog {
            id: restart
            objectName: "restartDownloadDialog"
            anchors.centerIn: parent
            width: Math.min(panel.dialogWidthLimit, 460)
            title: "Restart download"
            modal: true
            closePolicy: Popup.CloseOnEscape
            palette.windowText: "#eeeaf2"
            property var task: null
            onOpened: contentItem.Window.window.requestActivate()
            onClosed: panel.showNextCompletion()
            contentItem: ColumnLayout {
                spacing: 12
                Frame {
                    Layout.fillWidth: true
                    padding: 12
                    background: Rectangle { radius: 12; color: "#211d26"; border.color: "#429c82b0" }
                    contentItem: ColumnLayout {
                        spacing: 7
                        RowLayout {
                            spacing: 8
                            Image { source: "assets/restart-warning.svg"; Layout.preferredWidth: 17; Layout.preferredHeight: 17 }
                            Label {
                                Layout.fillWidth: true
                                text: qsTr("Start from the beginning?")
                                font.family: dialogHeadingFont.name
                                font.pixelSize: 14
                                font.bold: true
                                color: "#eeeaf2"
                                wrapMode: Text.Wrap
                            }
                        }
                        Label {
                            text: restart.task?.filename ?? ""
                            color: "#d5b4ed"
                            Layout.fillWidth: true
                            elide: Text.ElideRight
                        }
                        Label {
                            text: qsTr("This download’s unfinished data and saved progress will be discarded. Existing completed files will stay where you saved them.")
                            color: "#c5bdce"
                            wrapMode: Text.WordWrap
                            Layout.fillWidth: true
                        }
                    }
                }
                RowLayout {
                    Layout.fillWidth: true
                    WeaveButton {
                        objectName: "cancelRestartButton"
                        text: "Keep download"
                        onClicked: restart.close()
                    }
                    Item { Layout.fillWidth: true }
                    WeaveButton {
                        objectName: "confirmRestartButton"
                        text: "Restart download"
                        background: Rectangle {
                            radius: 8
                            color: "#463d65"
                        }
                        enabled: panel.connected && !panel.busy
                        onClicked: {
                            panel.command("/tasks/" + restart.task.id + "/restart", null, null);
                            restart.close();
                        }
                    }
                }
            }
        }
        CompletionDialog {
            id: completion
            ownerWindow: panel.Window.window
            onReviewRequested: (taskId, payload) => {
                completion.chooserPending = true;
                completion.actionError = "";
                completion.inspected = null;
                panel.request("POST", "/music/review/" + taskId, payload, (ok, result) => {
                    completion.chooserPending = false;
                    if (ok) completion.inspected = result;
                    else completion.actionError = result.error || "Could not inspect this video.";
                });
            }
            onApprovalRequested: (taskId, reviewId) => {
                completion.chooserPending = true;
                panel.request("POST", "/music/review/" + taskId + "/approve", { id: reviewId }, (ok, result) => {
                    completion.chooserPending = false;
                    if (ok) {
                        completion.close();
                        panel.refresh();
                    } else completion.actionError = result.error || "Could not queue this track.";
                });
            }
            width: Math.min(panel.dialogWidthLimit, trackReview ? 560 : 460)
            reviewHeightLimit: panel.dialogHeightLimit
            onClosed: panel.showNextCompletion()
            onRevealRequested: taskId => {
                panel.request("POST", "/tasks/" + taskId + "/reveal", null, (ok, data) => {
                    if (completion.task?.id === taskId)
                        completion.actionError = ok ? "" : data.error || qsTr("Syphon could not select the file.");
                });
            }
            onOpenWithRequested: taskId => {
                completion.chooserPending = true;
                completion.actionError = "";
                panel.request("POST", "/tasks/" + taskId + "/open-with", null, (ok, data) => {
                    completion.chooserPending = false;
                    if (!ok && completion.task?.id === taskId)
                        completion.actionError = data.error || "Syphon could not open the app chooser.";
                });
            }
        }
        AlignedDownloadDialog {
            id: dialog
            objectName: "downloadOptionsDialog"
            readonly property real formHeight: header.height + padding * 2 + optionsForm.implicitHeight
            width: Math.min(580, panel.dialogWidthLimit)
            hostHeight: Math.min(panel.dialogHeightLimit, dialog.playlistMode ? 530
                : Math.max(dialog.formHeight, duplicate.visible ? duplicate.implicitHeight + 20 : 0))
            onClosed: {
                playlistReview.reset();
                const handoff = panel.browserHandoff;
                panel.browserHandoff = null;
                if (handoff)
                    panel.request("POST", "/browser/" + handoff.requestId + "/cancel", null, () => {});
                Qt.callLater(panel.showNextCompletion);
            }
            dim: false
            title: "Download options"
            palette.windowText: "#eeeaf2"
            palette.text: "#eeeaf2"
            palette.base: "#222125"
            modal: true
            onOpened: source.forceActiveFocus()
            footer: RowLayout {
                id: playlistActions
                visible: dialog.playlistMode
                readonly property bool canQueue: dialog.playlistMode && panel.connected && !panel.busy
                    && playlistReview.positions.length > 0 && destination.text.trim() !== ""

                function submit(start: bool) {
                    const folder = destination.text.trim();
                    panel.command("/youtube/playlist/queue",
                        {id: playlistReview.reviewId, positions: playlistReview.positions,
                            folder: folder, format: playlistReview.outputFormat, start: start},
                        () => {
                            if (rememberFolder.checked)
                                panel.savedDownloadFolder = folder;
                            dialog.close();
                        });
                }

                PlaylistReviewButton {
                    Layout.leftMargin: 14
                    Layout.bottomMargin: 12
                    text: qsTr("Cancel")
                    enabled: !panel.busy
                    quiet: true
                    onClicked: dialog.close()
                }
                Item { Layout.fillWidth: true }
                Label {
                    text: qsTr("Playlist order")
                    color: "#c5bdce"
                    font.pixelSize: 12
                    Layout.bottomMargin: 12
                }
                PlaylistReviewButton {
                    objectName: "queueYoutubePlaylist"
                    Layout.bottomMargin: 12
                    text: qsTr("Add %1 to queue").arg(playlistReview.positions.length)
                    enabled: playlistActions.canQueue
                    onClicked: playlistActions.submit(false)
                }
                PlaylistReviewButton {
                    objectName: "startYoutubePlaylist"
                    Layout.rightMargin: 14
                    Layout.bottomMargin: 12
                    text: qsTr("Download now")
                    primary: true
                    enabled: playlistActions.canQueue
                    onClicked: playlistActions.submit(true)
                }
            }
            contentItem: ScrollView {
                id: optionsScroll
                clip: true
                contentWidth: availableWidth
                ScrollBar.horizontal.policy: ScrollBar.AlwaysOff
                ScrollBar.vertical: WeaveScrollBar {
                    id: optionsScrollBar
                    parent: optionsScroll.contentItem
                    x: optionsScroll.width - width
                    y: 0
                    height: optionsScroll.availableHeight
                    policy: dialog.playlistMode ? ScrollBar.AlwaysOff : ScrollBar.AsNeeded
                    visible: !dialog.playlistMode && optionsScroll.visible && optionsScroll.contentHeight > optionsScroll.availableHeight + 0.5
                }

                ColumnLayout {
                    id: optionsForm
                    width: optionsScroll.availableWidth
                    spacing: 10
                    ColumnLayout {
                        visible: !dialog.playlistMode
                        Layout.fillWidth: true
                        Layout.bottomMargin: 4
                        spacing: 4

                        Rectangle {
                            Layout.fillWidth: true
                            implicitHeight: summaryText.implicitHeight + 12
                            color: "transparent"

                            Rectangle { width: 2; height: parent.height; color: "#9989ef" }
                            Label {
                                id: summaryText
                                anchors.left: parent.left
                                anchors.leftMargin: 12
                                anchors.verticalCenter: parent.verticalCenter
                                text: "New download"
                                color: "#eeeaf2"
                                font.pixelSize: 17
                                font.bold: true
                            }
                        }
                    }
                    Label {
                        visible: text !== ""
                        text: panel.browserHandoff?.quality ?? ""
                        color: "#eeeaf2"
                    }
                    RowLayout {
                        visible: !panel.browserHandoff && !dialog.playlistMode
                        WeaveButton {
                            text: "Direct link"
                            selected: !dialog.spotifyMode
                            enabled: !panel.busy && !dialog.spotifyBatchRunning
                            onClicked: dialog.chooseSource(false)
                        }
                        WeaveButton {
                            text: "Spotify Track, Album or Playlist"
                            selected: dialog.spotifyMode
                            enabled: !panel.busy && !dialog.spotifyBatchRunning
                            onClicked: dialog.chooseSource(true)
                        }
                    }
                    RowLayout {
                        Layout.fillWidth: true
                        Label { text: dialog.spotifyMode && !panel.browserHandoff ? "Spotify link" : "Source URL"; Layout.preferredWidth: 92; Layout.minimumWidth: 92; color: "#d3cbdc" }
                        WovenField {
                            id: source
                            onTextChanged: {
                                playlistReview.reset();
                                dialog.resetSpotify();
                                videoNameLookup.generation++;
                                videoNameLookup.stop();
                                if (!panel.browserHandoff && dialog.sourceMatch && !dialog.playlistMode)
                                    videoNameLookup.restart();
                                if (!panel.browserHandoff && /^https:\/\/open\.spotify\.com\//i.test(text.trim())) {
                                    dialog.spotifyMode = true;
                                    spotifyLookup.restart();
                                }
                            }
                            readOnly: panel.browserHandoff !== null || dialog.spotifyBatchRunning || (dialog.playlistMode && panel.busy)
                            objectName: "source"
                            Layout.fillWidth: true
                            Layout.minimumWidth: 0
                            Layout.preferredWidth: 160
                            placeholderText: dialog.spotifyMode && !panel.browserHandoff ? "https://open.spotify.com/…" : "Download URL"
                            Accessible.name: placeholderText
                            selectByMouse: true
                            onEditingFinished: {
                                if (dialog.spotifyMode || panel.browserHandoff)
                                    return;
                                if (videoNameLookup.edited || (filename.text.trim() !== "" && filename.text !== dialog.suggestedName))
                                    return;
                                const match = dialog.sourceMatch;
                                if (!match) {
                                    filename.clear();
                                    dialog.suggestedName = "";
                                    return;
                                }
                                let leaf = (match[1] || "").split("/").pop();
                                try { leaf = decodeURIComponent(leaf); }
                                catch (_) {}
                                leaf = leaf.replace(/[<>:"/\\|?*\u0000-\u001f]/g, "_").replace(/[. ]+$/, "");
                                dialog.suggestedName = leaf || "download";
                                filename.text = dialog.suggestedName;
                            }
                        }
                        WeaveButton {
                            objectName: "openOriginalPageButton"
                            compact: true
                            text: qsTr("Open page")
                            readonly property string targetUrl: panel.webPageUrl(panel.browserHandoff?.sourcePage)
                                || panel.webPageUrl(panel.browserHandoff?.url) || panel.webPageUrl(source.text)
                            enabled: targetUrl !== ""
                            onClicked: panel.openExternalPage(targetUrl)
                            ToolTip.visible: hovered
                            ToolTip.text: qsTr("Open original page")
                        }
                    }
                    Timer {
                        id: videoNameLookup
                        property int generation: 0
                        property bool edited: false
                        interval: 400
                        onTriggered: {
                            if (!dialog.visible || dialog.spotifyMode || panel.browserHandoff || edited)
                                return;
                            const requestGeneration = generation;
                            panel.request("POST", "/media/filename", { url: source.text.trim() }, (ok, result) => {
                                if (!ok || !result.filename || requestGeneration !== generation ||
                                        !dialog.visible || dialog.spotifyMode || edited ||
                                        (filename.text !== "" && filename.text !== dialog.suggestedName))
                                    return;
                                dialog.suggestedName = result.filename;
                                filename.text = result.filename;
                            });
                        }
                    }
                    Timer {
                        id: spotifyLookup
                        interval: 400
                        onTriggered: dialog.loadSpotifyDetails()
                    }
                    Label {
                        visible: dialog.spotifyMode && dialog.spotifyStatus !== ""
                        text: dialog.spotifyStatus
                        wrapMode: Text.WordWrap
                        color: "#b6afbf"
                        Layout.fillWidth: true
                    }
                    RowLayout {
                        visible: dialog.spotifyDetails !== null
                        Image {
                            source: dialog.spotifyDetails?.artworkPreview ?? dialog.spotifyDetails?.artwork ?? ""
                            Layout.preferredWidth: 48
                            Layout.preferredHeight: 48
                            fillMode: Image.PreserveAspectFit
                            asynchronous: true
                        }
                        Label {
                            Layout.fillWidth: true
                            wrapMode: Text.WordWrap
                            color: "#eeeaf2"
                            text: {
                                const details = dialog.spotifyDetails;
                                if (!details) return "";
                                if (details.tracks)
                                    return details.title + "\n" + (details.kind === "album" ? "Album" : "Playlist")
                                        + " · " + details.tracks.length + " tracks"
                                        + (details.artist || details.releaseDate ? "\n" + [details.artist, details.releaseDate].filter(value => value).join(" · ") : "");
                                return details.title + "\n" + details.artist + " · "
                                    + (details.durationMs / 1000).toFixed(1) + " s"
                                    + (details.album ? "\n" + details.album : "");
                            }
                        }
                    }
                    WeaveDropdown {
                        id: albumTrack
                        objectName: "spotifyTrackSelection"
                        visible: !!dialog.spotifyDetails?.tracks
                        Layout.fillWidth: true
                        Layout.minimumWidth: 0
                        Layout.preferredWidth: 160
                        textRole: "title"
                        model: [{ title: "All tracks" }].concat(dialog.spotifyDetails?.tracks ?? [])
                        enabled: !dialog.spotifyBatchRunning
                        Accessible.name: "Spotify tracks"
                    }
                    Label {
                        objectName: "sourceValidationMessage"
                        visible: source.text.trim() !== "" && dialog.sourceMatch === null
                        text: /^https?:\/\/[^/?#]*@/i.test(source.text.trim())
                            ? qsTr("Remove the username and password from the URL.")
                            : qsTr("Enter an HTTP or HTTPS download URL.")
                        color: "#ffb8c2"
                        Layout.fillWidth: true
                        wrapMode: Text.WordWrap
                    }
                    YoutubePlaylistReview {
                        id: playlistReview
                        visible: dialog.playlistMode
                        Layout.fillWidth: true
                        sourceUrl: source.text.trim()
                        // Leave room for the URL, review controls, format and destination.
                        listHeightLimit: Math.max(48, optionsScroll.availableHeight - 260)
                        request: (method, path, body, done) => panel.request(method, path, body, done)
                        enabled: panel.connected && !panel.busy
                    }
                    RowLayout {
                        Layout.fillWidth: true
                        visible: !dialog.playlistMode && !dialog.spotifyDetails?.tracks
                        Label { text: "File name"; Layout.preferredWidth: 92; Layout.minimumWidth: 92; color: "#d3cbdc"; visible: !dialog.spotifyDetails?.tracks }
                        WovenField {
                            id: filename
                            visible: !dialog.spotifyDetails?.tracks
                            objectName: "filename"
                            onTextEdited: videoNameLookup.edited = true
                            Layout.fillWidth: true
                            Layout.minimumWidth: 0
                            Layout.preferredWidth: 160
                            Accessible.name: "File name"
                            selectByMouse: true
                        }
                    }
                    Rectangle {
                        Layout.fillWidth: true
                        Layout.preferredHeight: 1
                        color: "#15ffffff"
                    }
                    RowLayout {
                        Layout.fillWidth: true
                        Label {
                            text: "Save to folder"
                            Layout.preferredWidth: 92
                            Layout.minimumWidth: 92
                            color: "#d3cbdc"
                        }
                        WovenField {
                            id: destination
                            objectName: "destination"
                            Layout.fillWidth: true
                            Layout.minimumWidth: 0
                            Layout.preferredWidth: 160
                            Accessible.name: "Save to folder"
                            selectByMouse: true
                        }
                        PlaylistReviewButton {
                            objectName: "browseFolderButton"
                            text: "Browse…"
                            onClicked: panel.chooseDownloadFolder(destination.text, false)
                        }
                    }
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 0
                        AlignedCheck {
                            id: rememberFolder
                            objectName: "rememberFolder"
                            text: "Remember this folder"
                            palette.windowText: "#eeeaf2"
                        }
                        AlignedCheck {
                            id: single
                            visible: !dialog.playlistMode
                            objectName: "singleConnection"
                            text: "Single connection"
                            palette.windowText: "#eeeaf2"
                        }
                    }
                    Label {
                        visible: panel.errorText !== ""
                        text: panel.errorText
                        color: "#ffb8c2"
                        Layout.fillWidth: true
                        wrapMode: Text.WordWrap
                    }
                    RowLayout {
                        visible: !dialog.playlistMode
                        Layout.fillWidth: true
                        WeaveButton {
                            objectName: "cancelDownloadOptions"
                            text: "Cancel"
                            flush: true
                            enabled: !panel.busy
                            onClicked: dialog.close()
                        }
                        Item { Layout.fillWidth: true }
                        Frame {
                            visible: !dialog.playlistMode
                            padding: 4
                            background: WeaveWell { radius: 12 }
                            contentItem: RowLayout {
                                spacing: 4
                                WeaveButton {
                                    objectName: "queueDownloadButton"
                                    text: "Add to queue"
                                    enabled: dialog.canSubmit
                                    onClicked: dialog.submit(false, panel.duplicatePreference, false)
                                }
                                WeaveButton {
                                    id: startDownloadAction
                                    objectName: "startDownloadButton"
                                    text: "Download now"
                                    background: Rectangle {
                                        radius: 8
                                        color: startDownloadAction.enabled ? "#463d65" : "#29282d"
                                        border.color: startDownloadAction.visualFocus ? "#c1b8ff" : "#55a497ee"
                                    }
                                    enabled: dialog.canSubmit
                                    onClicked: dialog.submit(true, panel.duplicatePreference, false)
                                }
                            }
                        }
                    }
                }
            }
            readonly property var sourceMatch: /^https?:\/\/[^/?#@\\\s]+(\/[^?#\\\s]*)?(?:[?#][^\s]*)?$/i.exec(source.text.trim())
            readonly property bool playlistMode: !panel.browserHandoff && /^https?:\/\/(?:www\.|m\.|music\.)?youtube\.com\/playlist(?:\?|$)/i.test(source.text.trim())
            readonly property string spotifyKind: {
                const match = /^https:\/\/open\.spotify\.com\/(track|album|playlist)\/[A-Za-z0-9]{22}\/?(?:[?#].*)?$/.exec(source.text.trim());
                return match ? match[1] : "";
            }
            property var spotifyDetails: null
            property int spotifyLookupGeneration: 0
            property string spotifyStatus: ""
            property bool spotifyBatchRunning: false
            property var spotifyQueued: ({})
            function resetSpotify() {
                spotifyLookup.stop();
                spotifyLookupGeneration++;
                spotifyDetails = null;
                spotifyStatus = "";
                spotifyQueued = ({});
                albumTrack.currentIndex = 0;
            }
            function loadSpotifyDetails() {
                if (!visible || !spotifyKind)
                    return;
                const generation = spotifyLookupGeneration;
                spotifyStatus = "Loading Spotify details…";
                panel.request("POST", spotifyKind === "track" ? "/music/track" : "/music/album",
                              { url: source.text.trim() }, (ok, data) => {
                    if (!visible || generation !== spotifyLookupGeneration)
                        return;
                    spotifyDetails = ok ? data : null;
                    spotifyStatus = ok ? "" : data.error || "Could not load Spotify details.";
                    albumTrack.currentIndex = 0;
                });
            }
            function submitSpotify(start: bool, folder: string) {
                const link = source.text.trim();
                const generation = spotifyLookupGeneration;
                const collection = spotifyDetails.tracks;
                const tracks = collection && albumTrack.currentIndex > 0
                    ? [collection[albumTrack.currentIndex - 1]] : collection || [{ url: link, title: spotifyDetails.title }];
                const pending = tracks.filter(track => !spotifyQueued[track.url]);
                const failed = [];
                const matchIds = [];
                const group = collection && albumTrack.currentIndex === 0;
                let queued = 0;
                spotifyBatchRunning = true;

                function finish() {
                    spotifyBatchRunning = false;
                    if (rememberFolder.checked)
                        preferences.downloadFolder = folder;
                    spotifyStatus = queued + " added" + (failed.length ? " · " + failed.length + " need review\n" + failed.slice(0, 4).join("\n") : ".");
                    panel.refresh();
                    if (queued && (group || !failed.length))
                        close();
                }

                function next(index) {
                    if (!visible || generation !== spotifyLookupGeneration) {
                        spotifyBatchRunning = false;
                        panel.refresh();
                        return;
                    }
                    if (index >= pending.length) {
                        if (group && matchIds.length) {
                            panel.request("POST", "/music/collection", { url: link, folder, matchIds, start }, (ok, result) => {
                                if (ok) {
                                    queued = result.added ?? matchIds.length;
                                } else {
                                    failed.push(result.error || "Could not queue collection.");
                                }
                                finish();
                            });
                        } else {
                            finish();
                        }
                        return;
                    }
                    const track = pending[index];
                    if (spotifyQueued[track.url]) {
                        next(index + 1);
                        return;
                    }
                    spotifyStatus = "Matching " + (index + 1) + " of " + pending.length + " · " + track.title;
                    panel.request("POST", "/music/match", { url: track.url, albumUrl: collection ? link : null }, (ok, match) => {
                        if (!visible || generation !== spotifyLookupGeneration) {
                            next(index + 1);
                            return;
                        }
                        if (!ok) {
                            failed.push(track.title + ": " + (match.error || "Matching failed."));
                            next(index + 1);
                            return;
                        }
                        if (group) {
                            matchIds.push(match.id);
                            next(index + 1);
                            return;
                        }
                        panel.request("POST", "/tasks", {
                            url: track.url, folder: folder, filename: collection ? match.filename : filename.text.trim() || match.filename,
                            musicMatchId: match.id, duplicateChoice: "numbered", start: start
                        }, (saved, result) => {
                            if (saved) {
                                if (generation === spotifyLookupGeneration)
                                    spotifyQueued[track.url] = true;
                                queued++;
                            } else {
                                failed.push(track.title + ": " + (result.error || "Could not add to Syphon."));
                            }
                            next(index + 1);
                        });
                    });
                }
                next(0);
            }
            property bool spotifyMode: false
            function chooseSource(spotify: bool) {
                if (spotifyMode === spotify)
                    return;
                spotifyMode = spotify;
                source.clear();
                filename.clear();
                suggestedName = "";
                panel.errorText = "";
                source.forceActiveFocus();
            }
            readonly property bool canSubmit: panel.connected && !panel.busy && sourceMatch !== null && !spotifyBatchRunning && destination.text.trim().length > 0
                && (spotifyMode && !panel.browserHandoff ? spotifyDetails !== null : filename.text.trim().length > 0)
            property bool startImmediately: false
            property string suggestedName: ""
            function submit(start: bool, choice: string, remember: bool) {
                startImmediately = start;
                const folder = destination.text.trim();
                if (spotifyMode && !panel.browserHandoff) {
                    submitSpotify(start, folder);
                    return;
                }
                const saveFolder = rememberFolder.checked;
                const payload = {
                    url: source.text.trim(),
                    folder: folder,
                    filename: filename.text.trim(),
                    automaticFilename: !videoNameLookup.edited,
                    singleConnection: single.checked,
                    duplicateChoice: choice,

                    start: start
                };
                if (panel.browserHandoff)
                    payload.browserRequestId = panel.browserHandoff.requestId;
                panel.command("/tasks", payload, result => {
                    if (remember && result.duplicateResolved)
                        panel.duplicatePreference = choice;
                    preferences.downloadFolder = saveFolder ? folder : "";
                    panel.browserHandoff = null;
                    dialog.close();
                    source.clear();
                    filename.clear();
                    dialog.suggestedName = "";
                }, data => {
                    duplicate.filename = data.filename;
                    duplicate.canReplace = data.canReplace;
                    keep.checked = true;

                    rememberChoice.checked = false;
                    duplicate.present();
                });
            }
        }
        AlignedDownloadDialog {
            id: duplicate
            objectName: "duplicateDownloadDialog"
            ownerWindow: dialog.floatingWindow ?? panel.Window.window
            onClosed: Qt.callLater(panel.showNextCompletion)
            anchors.centerIn: parent
            width: Math.min(480, panel.dialogWidthLimit)
            title: "Duplicate download"
            modal: true
            palette.windowText: "#eeeaf2"
            property string filename
            property bool canReplace
            contentItem: ColumnLayout {
                spacing: 10
                RowLayout {
                    Layout.fillWidth: true
                    spacing: 10
                    Rectangle {
                        Layout.fillHeight: true
                        Layout.preferredWidth: 2
                        color: "#9989ef"
                    }
                    ColumnLayout {
                        Layout.fillWidth: true
                        Layout.topMargin: 4
                        Layout.bottomMargin: 4
                        spacing: 4
                        Label {
                            Layout.fillWidth: true
                            text: qsTr("This download already exists")
                            font.family: dialogHeadingFont.name
                            font.pixelSize: 15
                            font.bold: true
                            color: "#eeeaf2"
                            wrapMode: Text.Wrap
                        }
                        Label {
                            Layout.fillWidth: true
                            text: duplicate.filename
                            color: "#c5bdce"
                            font.pixelSize: 12
                            elide: Text.ElideRight
                        }
                    }
                }
                ButtonGroup { id: choices }
                Frame {
                    Layout.fillWidth: true
                    padding: 6
                    background: WeaveWell { radius: 12 }
                    contentItem: ColumnLayout {
                        spacing: 5
                        DuplicateOption {
                            id: numbered
                            objectName: "numbered"
                            text: qsTr("Download a fresh copy")
                            detail: qsTr("Save it with a numbered filename.")
                            ButtonGroup.group: choices
                        }
                        DuplicateOption {
                            id: replace
                            objectName: "replace"
                            text: qsTr("Replace the old file")
                            detail: enabled ? qsTr("Replace it after the fresh download succeeds.")
                                            : qsTr("Replacement is unavailable for this download.")
                            enabled: duplicate.canReplace
                            ButtonGroup.group: choices
                        }
                        DuplicateOption {
                            id: keep
                            objectName: "keep"
                            text: qsTr("Use the existing file")
                            detail: qsTr("Resume it if the download is unfinished.")
                            checked: true
                            ButtonGroup.group: choices
                        }
                    }
                }
                AlignedCheck {
                    id: rememberChoice
                    objectName: "rememberDuplicateChoice"
                    text: qsTr("Remember this choice")
                    Accessible.description: qsTr("Change it in Settings")
                    contentItem: ColumnLayout {
                        spacing: 3
                        Label { text: rememberChoice.text; color: "#eeeaf2"; Accessible.ignored: true }
                        Label { text: rememberChoice.Accessible.description; color: "#c5bdce"; font.pixelSize: 11; Accessible.ignored: true }
                    }
                }
                RowLayout {
                    Layout.fillWidth: true
                    DuplicateAction {
                        objectName: "cancelDuplicate"
                        text: "Cancel"
                        onClicked: duplicate.close()
                    }
                    Item { Layout.fillWidth: true }
                    DuplicateAction {
                        objectName: "confirmDuplicate"
                        text: "Continue"
                        primary: true
                        enabled: panel.connected && !panel.busy
                        onClicked: {
                            duplicate.close();
                            dialog.submit(dialog.startImmediately, replace.checked ? "replace" : numbered.checked ? "numbered" : "existing", rememberChoice.checked);
                        }
                    }
                }
            }
        }
    }
}




