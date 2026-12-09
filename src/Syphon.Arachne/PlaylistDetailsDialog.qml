pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

FloatingDialog {
    id: dialog
    objectName: "playlistDetailsDialog"
    width: Math.min(660, availableScreenWidth - 24)
    title: qsTr("Playlist details")
    padding: 16
    contentHeight: Math.max(160, Math.min(470, availableScreenHeight - 120))
    modal: true
    property string groupId: ""
    property var group: null
    property var sendRequest
    property bool commandsAvailable: true
    readonly property bool groupAvailable: !!group
    property var items: []
    property bool onlyFailed: false
    property bool loading: false
    property bool retrying: false
    property bool retryAfterLoad: false
    property string errorText: ""
    property string feedback: ""
    property int generation: 0
    readonly property var filteredItems: onlyFailed ? items.filter(item => item.state === "Failed") : items
    readonly property int failedCount: items.filter(item => item.state === "Failed").length
    signal transfersChanged()
    FontLoader { id: bodyFont; source: "assets/chivo.ttf" }
    FontLoader { id: headingFont; source: "assets/zalandosansexpanded.ttf" }
    font.family: bodyFont.name
    font.pixelSize: 13
    background: ArachneSurface {}

    function openGroup(id, retry = false) {
        generation++;
        groupId = id;
        items = [];
        onlyFailed = false;
        errorText = "";
        feedback = "";
        loading = false;
        retrying = false;
        retryAfterLoad = retry;
        present();
        reload();
    }
    function reload() {
        if (!visible || !groupAvailable || loading || retrying || !commandsAvailable) return;
        loading = true;
        const epoch = generation;
        sendRequest("GET", "/tasks/" + groupId + "/items", null, (ok, data) => {
            if (epoch !== generation || !visible) return;
            loading = false;
            if (ok && Array.isArray(data.items)) {
                const position = list.contentY;
                items = data.items;
                errorText = "";
                Qt.callLater(() => { if (epoch === generation && visible) list.contentY = Math.max(0, Math.min(position, list.contentHeight - list.height)); });
                if (retryAfterLoad) {
                    retryAfterLoad = false;
                    Qt.callLater(() => { if (epoch === generation && visible) dialog.retryFailed(); });
                }
            } else errorText = qsTr("Playlist details could not be refreshed. Check the desktop connection and try again.");
        });
    }
    function retryFailed() {
        if (!groupAvailable || !commandsAvailable || loading || retrying || failedCount === 0) return;
        retrying = true;
        const epoch = generation;
        sendRequest("POST", "/tasks/" + groupId + "/retry-failed", null, (ok, data) => {
            transfersChanged();
            if (epoch !== generation || !visible) return;
            retrying = false;
            if (ok) {
                feedback = !data.retried ? qsTr("No items were retried.") : data.retried === 1 ? qsTr("1 failed item queued for retry.")
                    : qsTr("%1 failed items queued for retry.").arg(data.retried);
                if (data.blocked?.length)
                    feedback += " " + qsTr("%1 items need attention. Select Failed to see the next steps.").arg(data.blocked.length)
                        + "\n" + data.blocked[0].message;
                errorText = "";
            } else errorText = qsTr("Failed items could not be retried. Check the desktop connection and try again.");
            reload();
        });
    }
    onClosed: { generation++; loading = false; retrying = false; }
    onGroupAvailableChanged: if (!groupAvailable) { generation++; items = []; loading = false; }
    Timer { interval: 1000; repeat: true; running: dialog.visible && dialog.groupAvailable; onTriggered: dialog.reload() }

    header: Item {
        implicitHeight: 48
        WindowDragArea { anchors.fill: parent; anchors.rightMargin: 56 }
        Rectangle { anchors.bottom: parent.bottom; width: parent.width; height: 1; color: "#18ffffff" }
        RowLayout {
            anchors.fill: parent
            anchors.leftMargin: 16; anchors.rightMargin: 14
            Label { Layout.fillWidth: true; text: dialog.title; color: "#eeeaf2"; font: dialog.font }
            WeaveButton { compact: true; text: qsTr("Close"); iconSource: "assets/close.svg"; onClicked: dialog.close() }
        }
    }
    contentItem: ColumnLayout {
        spacing: 12
        Label {
            Layout.fillWidth: true; Layout.minimumWidth: 0
            text: dialog.group?.filename ?? qsTr("Playlist no longer in the queue")
            textFormat: Text.PlainText
            font.family: headingFont.name; font.pixelSize: 19; font.weight: Font.DemiBold
            color: "#eeeaf2"; elide: Text.ElideRight
        }
        RowLayout {
            Layout.fillWidth: true
            WeaveButton { text: qsTr("All items · %1").arg(dialog.items.length); compact: true; selected: !dialog.onlyFailed; onClicked: dialog.onlyFailed = false }
            WeaveButton { objectName: "playlistFailedFilter"; text: qsTr("Failed · %1").arg(dialog.failedCount); compact: true; selected: dialog.onlyFailed; onClicked: dialog.onlyFailed = true }
            Item { Layout.fillWidth: true }
            WeaveButton { text: qsTr("Refresh"); compact: true; enabled: dialog.commandsAvailable && dialog.groupAvailable && !dialog.loading && !dialog.retrying; onClicked: dialog.reload() }
        }
        Frame {
            Layout.fillWidth: true; Layout.fillHeight: true; Layout.minimumHeight: 100
            padding: 9
            background: WeaveWell { radius: 12 }
            ListView {
                id: list
                objectName: "playlistItemsList"
                anchors.fill: parent
                anchors.rightMargin: 15
                clip: true
                spacing: 0
                model: dialog.filteredItems
                boundsBehavior: Flickable.StopAtBounds
                ScrollBar.vertical: WeaveScrollBar {
                    objectName: "playlistItemsScrollbar"
                    parent: list.parent
                    anchors.right: parent.right; anchors.top: parent.top; anchors.bottom: parent.bottom
                    visible: list.contentHeight > list.height + 1
                }
                delegate: ColumnLayout {
                    required property var modelData
                    width: list.width
                    spacing: 5
                    Label {
                        Layout.fillWidth: true; Layout.topMargin: 10
                        text: modelData.title; color: "#eeeaf2"; font.family: dialog.font.family; font.pixelSize: dialog.font.pixelSize; font.bold: true
                        textFormat: Text.PlainText
                        elide: Text.ElideRight
                    }
                    Label {
                        Layout.fillWidth: true
                        text: modelData.state + (modelData.recovery ? " · " + modelData.recovery.summary
                            : modelData.message ? " · " + modelData.message : "")
                        color: modelData.state === "Failed" ? "#e9b0b9" : "#c5bdce"
                        textFormat: Text.PlainText
                        font: dialog.font; wrapMode: Text.Wrap
                    }
                    Label {
                        Layout.fillWidth: true
                        visible: !!modelData.recovery
                        text: modelData.recovery?.nextStep ?? ""
                        font: dialog.font; color: "#c5bdce"; wrapMode: Text.Wrap
                    }
                    Rectangle { Layout.fillWidth: true; Layout.topMargin: 7; height: 1; color: "#18ffffff" }
                }
                Label {
                    anchors.centerIn: parent
                    width: parent.width - 24
                    horizontalAlignment: Text.AlignHCenter
                    text: !dialog.groupAvailable ? qsTr("This playlist was removed from the queue.")
                        : dialog.loading && !dialog.items.length ? qsTr("Loading playlist items…")
                        : dialog.onlyFailed ? qsTr("No failed items.") : qsTr("No playlist items to show.")
                    visible: list.count === 0
                    color: "#c5bdce"; font: dialog.font; wrapMode: Text.Wrap
                }
            }
        }
        Label {
            Layout.fillWidth: true
            visible: text !== ""
            text: dialog.errorText || dialog.feedback
            color: dialog.errorText ? "#e9b0b9" : "#c5bdce"
            font: dialog.font; wrapMode: Text.Wrap
            maximumLineCount: 4; elide: Text.ElideRight
        }
        RowLayout {
            Layout.fillWidth: true
            Label { Layout.fillWidth: true; text: qsTr("Completed items stay saved."); color: "#c5bdce"; font: dialog.font; wrapMode: Text.Wrap }
            WeaveButton {
                objectName: "retryFailedItemsButton"
                text: dialog.retrying ? qsTr("Retrying…") : qsTr("Retry failed items")
                primary: true
                enabled: dialog.commandsAvailable && dialog.groupAvailable && dialog.failedCount > 0 && !dialog.loading && !dialog.retrying
                onClicked: dialog.retryFailed()
            }
        }
    }
}
