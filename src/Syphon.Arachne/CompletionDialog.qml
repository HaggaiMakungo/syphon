pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

FloatingDialog {
    id: dialog
    objectName: "downloadCompletionDialog"
    property real reviewHeightLimit: 540
    title: dialog.task?.unmatched?.length ? "Spotify track review" : dialog.task?.collection ? "Collection download finished" : "Download complete"
    modal: true
    padding: 0
    readonly property bool trackReview: !!task?.unmatched?.length
    FontLoader { id: bodyFont; source: "assets/chivo.ttf" }
    font.family: bodyFont.name
    font.pixelSize: 14
    palette.windowText: "#eeeaf2"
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
            anchors.leftMargin: 16
            anchors.rightMargin: 14
            spacing: 8
            Label {
                Layout.fillWidth: true
                Layout.minimumWidth: 0
                Layout.fillHeight: true
                verticalAlignment: Text.AlignVCenter
                text: dialog.title
                font.weight: Font.DemiBold
                color: "#eeeaf2"
                elide: Text.ElideRight
            }
            WeaveButton {
                Layout.preferredWidth: 30
                Layout.preferredHeight: 30
                compact: true
                text: "Close"
                iconSource: "assets/close.svg"
                onClicked: dialog.close()
            }
        }
    }
    FontLoader { id: headingFont; source: "assets/zalandosansexpanded.ttf" }
    property var task: null
    property string actionError: ""
    property bool chooserPending: false
    signal revealRequested(string taskId)
    signal openWithRequested(string taskId)

    property var inspected: null
    signal reviewRequested(string taskId, var payload)
    signal approvalRequested(string taskId, string reviewId)

    function duration(seconds: real): string {
        const rounded = Math.round(seconds);
        return Math.floor(rounded / 60) + ":" + String(rounded % 60).padStart(2, "0");
    }

    function showTask(download: var) {
        reviewScroll.contentY = 0;
        inspected = null;
        review.trackIndex = 0;
        review.youtubeText = "";
        review.spotifyText = "";
        task = download;
        actionError = "";
        present();
    }

    function openLocation(location: string) {
        actionError = Qt.openUrlExternally(location) ? "" : "Syphon could not open that location.";
    }

    contentItem: Item {
        readonly property real contentMargin: 16
        implicitHeight: bodyColumn.implicitHeight + contentMargin * 2
        ColumnLayout {
            id: bodyColumn
            anchors.fill: parent
            anchors.margins: parent.contentMargin
            spacing: 12

            Rectangle {
                visible: !dialog.trackReview
                Layout.fillWidth: true
                implicitHeight: summary.implicitHeight + 24
                radius: 12
                color: "#25202e"
                border.color: "#5f5370"

                RowLayout {
                    id: summary
                    anchors.left: parent.left
                    anchors.right: parent.right
                    anchors.verticalCenter: parent.verticalCenter
                    anchors.margins: 12
                    spacing: 12

                    Rectangle {
                        Layout.preferredWidth: 38
                        Layout.preferredHeight: 38
                        Layout.alignment: Qt.AlignVCenter
                        radius: 10
                        color: "#463b57"
                        border.color: "#6b5a85"
                        Image {
                            anchors.centerIn: parent
                            width: 20
                            height: 20
                            source: "assets/download-document-complete.svg"
                        }
                    }
                    ColumnLayout {
                        Layout.fillWidth: true
                        Layout.minimumWidth: 0
                        Layout.alignment: Qt.AlignVCenter
                        spacing: 3
                        Label {
                            Layout.fillWidth: true
                            Layout.minimumWidth: 0
                            text: dialog.task?.filename ?? ""
                            color: "#eeeaf2"
                            font.family: headingFont.name
                            font.weight: Font.DemiBold
                            font.pixelSize: 13
                            maximumLineCount: 2
                            wrapMode: Text.WrapAnywhere
                            elide: Text.ElideRight
                        }
                        Label {
                            Layout.fillWidth: true
                            Layout.minimumWidth: 0
                            text: dialog.task?.collection ? dialog.task.message : dialog.task
                                ? qsTr("%1 · Download complete").arg(Qt.locale().formattedDataSize(dialog.task.received ?? 0)) : ""
                            color: "#c5bdce"
                            font.pixelSize: 12
                            wrapMode: Text.Wrap
                        }
                    }
                    WeaveButton {
                        id: dragFile
                        objectName: "completedFileDragHandle"
                        visible: !dialog.task?.collection
                        Layout.alignment: Qt.AlignVCenter
                        Layout.minimumWidth: implicitWidth
                        text: qsTr("Drag file")
                        enabled: !!dialog.task?.completedFile
                        hoverEnabled: true
                        contentItem: RowLayout {
                            spacing: 6
                            Label { text: "⠿"; color: "#c2b4ff"; font.pixelSize: 17; Accessible.ignored: true }
                            Label { text: dragFile.text; color: "#eeeaf2"; font.pixelSize: 12; Accessible.ignored: true }
                        }
                        implicitWidth: contentItem.implicitWidth + leftPadding + rightPadding
                        implicitHeight: 34
                        leftPadding: 10
                        rightPadding: 14
                        background: Rectangle {
                            radius: 8
                            color: dragFile.hovered || fileDrag.active ? "#493d5a" : "#352b43"
                            border.color: dragFile.visualFocus ? "#c2baff" : "#77658d"
                        }
                        Drag.dragType: Drag.Automatic
                        Drag.supportedActions: Qt.MoveAction
                        Drag.proposedAction: Qt.MoveAction
                        Drag.mimeData: ({
                            "text/uri-list": dialog.task?.completedFile?.url
                                ? dialog.task.completedFile.url + "\r\n" : ""
                        })
                        Drag.active: fileDrag.active && dragFile.enabled
                        DragHandler {
                            id: fileDrag
                            target: null
                            cursorShape: Qt.DragMoveCursor
                        }
                    }
                }
            }
            Flickable {
                id: reviewScroll
                visible: dialog.trackReview
                Layout.fillWidth: true
                Layout.preferredHeight: Math.min(contentHeight, Math.max(0,
                    dialog.reviewHeightLimit - dialog.header.height -
                    bodyColumn.anchors.margins * 2 - 12))
                contentWidth: width
                contentHeight: review.implicitHeight
                flickableDirection: Flickable.VerticalFlick
                boundsBehavior: Flickable.StopAtBounds
                clip: true
                ScrollBar.vertical: WeaveScrollBar {
                    id: reviewBar
                    visible: reviewScroll.contentHeight > reviewScroll.height + 0.5
                }

                SpotifyTrackReview {
                    id: review
                    width: reviewScroll.width - (reviewBar.visible ? 14 : 0)
                    height: implicitHeight
                    task: dialog.task
                    inspected: dialog.inspected
                    pending: dialog.chooserPending
                    onEdited: dialog.inspected = null
                    onCompareRequested: (title, videoUrl, sourceUrl) => dialog.reviewRequested(dialog.task.id, {title, videoUrl, sourceUrl})
                    onApprovalRequested: reviewId => dialog.approvalRequested(dialog.task.id, reviewId)
                    onOpenRequested: url => dialog.openLocation(url)
                }
            }
            Frame {
                visible: !dialog.trackReview
                Layout.fillWidth: true
                padding: 10
                background: WeaveWell {
                    radius: 10
                    border.color: "#1effffff"
                }
                contentItem: RowLayout {
                    spacing: 10
                    ColumnLayout {
                        Layout.fillWidth: true
                        Layout.minimumWidth: 0
                        spacing: 3
                        Label {
                            Layout.fillWidth: true
                            Layout.minimumWidth: 0
                            text: dialog.task?.collection ? qsTr("Saved folder path") : qsTr("Saved file path")
                            color: "#ded3e6"
                            font.pixelSize: 11
                            font.bold: true
                        }
                        Label {
                            id: completedPath
                            Layout.fillWidth: true
                            Layout.minimumWidth: 0
                            text: dialog.task?.completedFile?.path ?? dialog.task?.reviewFolder?.path ?? ""
                            Accessible.name: qsTr("Completed file path")
                            Accessible.description: text
                            elide: Text.ElideMiddle
                            color: "#c5bdce"
                            font.pixelSize: 12
                            HoverHandler { id: pathHover }
                            ToolTip.visible: pathHover.hovered && truncated
                            ToolTip.text: text
                            TextEdit { id: pathClipboard; visible: false; text: completedPath.text }
                        }
                    }
                    WeaveButton {
                        objectName: "copyCompletedPathButton"
                        Layout.alignment: Qt.AlignVCenter
                        compact: true
                        matte: true
                        text: dialog.task?.collection ? qsTr("Copy folder path") : qsTr("Copy file path")
                        onClicked: {
                            pathClipboard.selectAll();
                            pathClipboard.copy();
                        }
                    }
                }
            }
            Label {
                visible: text !== ""
                Layout.fillWidth: true
                Layout.minimumWidth: 0
                wrapMode: Text.Wrap
                font.pixelSize: 12
                text: dialog.actionError
                color: "#ffb8c2"
            }
        }
    }

    footer: Item {
        visible: !dialog.trackReview
        implicitHeight: visible ? footerRow.implicitHeight + 24 : 0
        Rectangle {
            anchors.top: parent.top
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.leftMargin: 16
            anchors.rightMargin: 16
            height: 1
            color: "#18ffffff"
        }
        RowLayout {
            id: footerRow
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter
            anchors.leftMargin: 16
            anchors.rightMargin: 16
            spacing: 8

            Flow {
                Layout.fillWidth: true
                Layout.minimumWidth: 0
                spacing: 8
                WeaveButton {
                    text: qsTr("Open")
                    compact: true
                    primary: true
                    visible: !dialog.task?.collection
                    enabled: !!dialog.task?.completedFile
                    onClicked: {
                        if (dialog.task?.completedFile?.url)
                            dialog.openLocation(dialog.task.completedFile.url);
                    }
                }
                WeaveButton {
                    objectName: "revealDownloadButton"
                    text: qsTr("Open folder")
                    compact: true
                    matte: true
                    onClicked: {
                        if (dialog.task?.completedFile && dialog.task.canOpenWith && !dialog.task.collection)
                            dialog.revealRequested(dialog.task.id);
                        else
                            dialog.openLocation(dialog.task.completedFile?.folderUrl ?? dialog.task.reviewFolder?.folderUrl);
                    }
                }
                WeaveButton {
                    objectName: "openWithButton"
                    text: qsTr("Open with")
                    compact: true
                    matte: true
                    visible: !!dialog.task?.canOpenWith
                    enabled: !dialog.chooserPending
                    onClicked: dialog.openWithRequested(dialog.task.id)
                }
            }
            WeaveButton {
                objectName: "closeCompletionButton"
                Layout.alignment: Qt.AlignTop
                text: qsTr("Close")
                compact: true
                onClicked: dialog.close()
            }
        }
    }
}
