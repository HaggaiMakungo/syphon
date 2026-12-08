pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

FixedFloatingWindow {
    id: floating
    objectName: "floatingTransfers"
    title: "Syphon transfers"
    designedWidth: expanded ? 470 : 354
    designedHeight: body.implicitHeight + 28
    color: "transparent"
    flags: Qt.Tool | Qt.FramelessWindowHint | (pinned ? Qt.WindowStaysOnTopHint : 0)
    onClosing: event => { event.accepted = false; hide(); }
    property bool pinned: false
    property bool expanded: true
    property bool positioned: false
    property bool commandsAvailable: true
    property var transfers: []
    readonly property var current: transfers[0] ?? null
    property var samples: []
    signal transferAction(string id, bool pause)
    signal mainWindowRequested()
    signal cancelRequested(string id)
    signal playlistDetailsRequested(string id)
    FontLoader {
        id: headingFont
        source: "assets/zalandosansexpanded.ttf"
    }
    FontLoader {
        id: bodyFont
        source: "assets/chivo.ttf"
    }

    component TransferLabel: Label {
        font.family: bodyFont.name
    }

    function fraction(task: var): real {
        if (task.collectionTracks > 0)
            return Math.max(0, Math.min(1, task.completedTracks / task.collectionTracks));
        const total = task.total || task.estimatedTotal || 0;
        return total > 0 ? Math.max(0, Math.min(1, task.received / total)) : 0;
    }

    function status(task: var): string {
        if (task.collection)
            return task.state + " · " + task.message;
        const total = task.total || task.estimatedTotal || 0;
        const rate = task.bytesPerSecond || 0;
        if (task.state !== "Downloading" || total <= task.received || rate <= 0)
            return task.state + (task.message ? " · " + task.message : "");
        const seconds = Math.ceil((total - task.received) / rate);
        if (seconds < 60)
            return qsTr("Downloading · %1 s left").arg(seconds);
        return qsTr("Downloading · %1 min left").arg(Math.ceil(seconds / 60));
    }

    onCurrentChanged: {
        if (samples.length && samples[0].id !== current?.id) {
            samples = [];
            ribbon.requestPaint();
        }
    }

    Timer {
        interval: 1000
        running: floating.visible && floating.expanded && !!floating.current
        repeat: true
        onTriggered: {
            floating.samples = floating.samples.concat({
                id: floating.current.id,
                rate: floating.current.bytesPerSecond || 0
            }).slice(-30);
            ribbon.requestPaint();
        }
    }

    Item {
        objectName: "floatingSurface"
        anchors.fill: parent
        ArachneSurface {
            anchors.fill: parent
        }

        ColumnLayout {
            id: body
            anchors.left: parent.left
            anchors.right: parent.right
            anchors.top: parent.top
            anchors.margins: 14
            spacing: 10

            RowLayout {
                Layout.fillWidth: true
                Image {
                    source: "assets/syphon-app-32.png"
                    Layout.preferredWidth: 26
                    Layout.preferredHeight: 24
                    fillMode: Image.PreserveAspectFit
                }
                TransferLabel {
                    Layout.fillHeight: true
                    verticalAlignment: Text.AlignVCenter
                    WindowDragArea { anchors.fill: parent }
                    text: "Syphon"
                    color: "#eeeaf2"
                    Layout.fillWidth: true
                }
                WeaveWell {
                    Layout.preferredWidth: controls.implicitWidth + 8
                    Layout.preferredHeight: controls.implicitHeight + 8
                    radius: 11
                    RowLayout {
                        id: controls
                        anchors.centerIn: parent
                        spacing: 3
                        WeaveButton {
                            objectName: "floatingOpenMainButton"
                            text: qsTr("Open downloads")
                            iconSource: "assets/tray-open.svg"
                            flush: true
                            onClicked: floating.mainWindowRequested()
                        }
                        WeaveButton {
                            text: floating.expanded ? "Collapse graph" : "Expand graph"
                            iconSource: "assets/transfer-expand.svg"
                            flush: true
                            onClicked: floating.expanded = !floating.expanded
                        }
                        WeaveButton {
                            text: floating.pinned ? "Unpin" : "Pin"
                            iconSource: "assets/transfer-pin.svg"
                            selected: floating.pinned
                            flush: true
                            onClicked: floating.pinned = !floating.pinned
                        }
                        WeaveButton {
                            text: "Close"
                            iconSource: "assets/close.svg"
                            flush: true
                            background: WeaveWell {
                                radius: 8
                            }
                            onClicked: floating.close()
                        }
                    }
                }
            }

            TransferLabel {
                visible: !floating.current
                text: "No active transfers"
                color: "#c5bdce"
            }
            Repeater {
                model: floating.transfers.slice(0, 1)
                delegate: RowLayout {
                    id: transfer
                    required property var modelData
                    readonly property bool paused: modelData.state === "Paused"
                    readonly property bool canPause: ["Queued", "Starting", "Downloading", "RetryWaiting", "Assembling"].includes(modelData.state)
                    Layout.fillWidth: true
                    spacing: 16
                    Frame {
                        padding: 8
                        background: WeaveWell {
                            radius: 14
                        }
                        contentItem: ColumnLayout {
                            spacing: 6
                            Rectangle {
                                Layout.alignment: Qt.AlignHCenter
                                Layout.preferredWidth: 48
                                Layout.preferredHeight: 48
                                radius: 24
                                color: "#8f85f0"
                                TransferLabel {
                                    anchors.centerIn: parent
                                    text: transfer.modelData.collectionTracks || transfer.modelData.total || transfer.modelData.estimatedTotal
                                        ? Math.round(floating.fraction(transfer.modelData) * 100) + "%" : "—"
                                    color: "#171322"
                                    font.bold: true
                                }
                            }
                            WeaveButton {
                                Layout.alignment: Qt.AlignHCenter
                                text: transfer.paused ? (transfer.modelData.restartRequired ? qsTr("Restart") : qsTr("Resume")) : qsTr("Pause")
                                iconSource: transfer.paused ? "assets/tray-resume.svg" : "assets/tray-pause.svg"
                                cornerRadius: 18
                                enabled: transfer.canPause || transfer.paused
                                onClicked: floating.transferAction(transfer.modelData.id, !transfer.paused)
                            }
                            WeaveButton {
                                objectName: "floatingCancelButton"
                                Layout.alignment: Qt.AlignHCenter
                                text: qsTr("Cancel download")
                                iconSource: "assets/close.svg"
                                cornerRadius: 18
                                enabled: floating.commandsAvailable && ["Queued", "Starting", "Downloading", "RetryWaiting", "Pausing", "Assembling", "Paused"].includes(transfer.modelData.state)
                                onClicked: floating.cancelRequested(transfer.modelData.id)
                            }
                            WeaveButton {
                                Layout.alignment: Qt.AlignHCenter
                                visible: floating.expanded
                                text: qsTr("Open folder")
                                iconSource: "assets/transfer-folder.svg"
                                cornerRadius: 18
                                enabled: !!(transfer.modelData.folderUrl || transfer.modelData.reviewFolder?.folderUrl)
                                onClicked: Qt.openUrlExternally(transfer.modelData.folderUrl || transfer.modelData.reviewFolder.folderUrl)
                            }
                            WeaveButton {
                                Layout.alignment: Qt.AlignHCenter
                                visible: !!transfer.modelData.collection
                                text: qsTr("Playlist items")
                                objectName: "floatingPlaylistDetailsButton"
                                iconSource: "assets/download-document.svg"
                                cornerRadius: 18
                                enabled: floating.commandsAvailable
                                onClicked: floating.playlistDetailsRequested(transfer.modelData.id)
                            }
                        }
                    }
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 8
                        TransferLabel {
                            text: transfer.modelData.filename
                            color: "#eeeaf2"
                            font.family: headingFont.name
                            font.weight: Font.DemiBold
                            font.pixelSize: floating.expanded ? 17 : 14
                            Layout.fillWidth: true
                            elide: Text.ElideRight
                        }
                        TransferLabel {
                            text: floating.status(transfer.modelData)
                            color: "#c5bdce"
                            Layout.fillWidth: true
                            wrapMode: Text.WordWrap
                        }
                        ProgressBar {
                            id: transferProgress
                            Layout.fillWidth: true
                            visible: transfer.modelData.collectionTracks > 0 || transfer.modelData.total > 0 || transfer.modelData.estimatedTotal > 0
                            value: floating.fraction(transfer.modelData)
                            background: WeaveWell {
                                implicitHeight: 9
                                radius: 5
                            }
                            contentItem: Item {
                                Rectangle {
                                    width: parent.width * transferProgress.visualPosition
                                    height: parent.height
                                    radius: height / 2
                                    color: "#8f85f0"
                                }
                            }
                        }
                        TransferActivityBar {
                            Layout.fillWidth: true
                            visible: !transferProgress.visible && ["Starting", "Downloading", "Assembling", "Publishing"].includes(transfer.modelData.state)
                        }
                        TransferLabel {
                            visible: transferProgress.visible && !transfer.modelData.collection
                            color: "#c5bdce"
                            font.pixelSize: 12
                            text: qsTr("%1 of %2").arg(Qt.locale().formattedDataSize(transfer.modelData.received || 0)).arg(Qt.locale().formattedDataSize(transfer.modelData.total || transfer.modelData.estimatedTotal || 0))
                        }
                    }
                }
            }
            RowLayout {
                visible: floating.expanded && !!floating.current
                Layout.fillWidth: true
                TransferLabel {
                    text: qsTr("Transfer speed")
                    color: "#eeeaf2"
                    Layout.fillWidth: true
                }
                TransferLabel {
                    text: floating.current?.state === "Paused" ? qsTr("Paused") : Qt.locale().formattedDataSize(floating.current?.bytesPerSecond || 0) + "/s"
                    color: "#eeeaf2"
                    font.bold: true
                }
            }
            Canvas {
                id: ribbon
                Layout.fillWidth: true
                Layout.preferredHeight: 160
                visible: floating.expanded && !!floating.current
                onWidthChanged: requestPaint()
                onHeightChanged: requestPaint()
                onPaint: {
                    const ctx = getContext("2d");
                    ctx.reset();
                    ctx.beginPath();
                    ctx.roundedRect(0, 0, width, height, 15, 15);
                    ctx.clip();
                    ctx.fillStyle = "#171719";
                    ctx.fillRect(0, 0, width, height);
                    ctx.strokeStyle = "#423850";
                    ctx.beginPath();
                    for (let i = 1; i < 8; ++i) {
                        const x = width * i / 8;
                        ctx.moveTo(x, 10);
                        ctx.lineTo(x, height - 10);
                    }
                    for (let i = 1; i < 4; ++i) {
                        const y = height * i / 4;
                        ctx.moveTo(0, y);
                        ctx.lineTo(width, y);
                    }
                    ctx.stroke();
                    const points = floating.samples;
                    if (points.length < 2)
                        return;
                    const max = Math.max(1, ...points.map(point => point.rate));
                    ctx.beginPath();
                    const step = (width - 9) / 29;
                    const plotted = points.map((point, i) => ({
                        x: step * (i + 30 - points.length),
                        y: height - 14 - (height - 28) * point.rate / max
                    }));
                    const slopes = plotted.map((point, i) => {
                        if (i === 0 || i === plotted.length - 1)
                            return 0;
                        const before = point.y - plotted[i - 1].y;
                        const after = plotted[i + 1].y - point.y;
                        return before * after > 0 ? 2 * before * after / (before + after) : 0;
                    });
                    ctx.moveTo(plotted[0].x, plotted[0].y);
                    for (let i = 1; i < plotted.length; i++) {
                        const from = plotted[i - 1];
                        const to = plotted[i];
                        ctx.bezierCurveTo(from.x + step / 3, from.y + slopes[i - 1] / 3,
                            to.x - step / 3, to.y - slopes[i] / 3, to.x, to.y);
                    }
                    const last = plotted[plotted.length - 1];
                    ctx.strokeStyle = "rgba(169,154,244,.18)";
                    ctx.lineWidth = 14;
                    ctx.stroke();
                    ctx.strokeStyle = "#b8a7fb";
                    ctx.lineWidth = 2.5;
                    ctx.stroke();
                    ctx.beginPath();
                    ctx.arc(last.x, last.y, 4, 0, 2 * Math.PI);
                    ctx.fillStyle = "#eee9ff";
                    ctx.fill();
                }
            }
            TransferLabel {
                visible: ribbon.visible
                Layout.alignment: Qt.AlignRight
                text: qsTr("Last 30 seconds")
                color: "#c5bdce"
                font.pixelSize: 11
            }
            Frame {
                visible: floating.transfers.length > 1
                Layout.fillWidth: true
                padding: 7
                background: WeaveWell {
                    radius: 12
                }
                contentItem: ColumnLayout {
                    spacing: 4
                    WeaveButton {
                        id: queue
                        checkable: true
                        checked: true
                        text: (checked ? "▾ " : "▸ ") + qsTr("%1 more downloads").arg(floating.transfers.length - 1)
                        flush: true
                    }
                    ScrollView {
                        id: queueScroll
                        visible: queue.checked
                        Layout.fillWidth: true
                        Layout.preferredHeight: Math.min(150, queueRows.implicitHeight)
                        rightPadding: 16
                        contentWidth: availableWidth
                        clip: true
                        ScrollBar.horizontal.policy: ScrollBar.AlwaysOff
                        ScrollBar.vertical: WeaveScrollBar {
                            parent: queueScroll
                            anchors.right: queueScroll.right
                            anchors.top: queueScroll.top
                            anchors.bottom: queueScroll.bottom
                            visible: queueScroll.visible && queueRows.implicitHeight > queueScroll.availableHeight + 0.5
                        }
                        ColumnLayout {
                            id: queueRows
                            width: queueScroll.availableWidth
                            spacing: 4
                            Repeater {
                                model: queue.checked ? floating.transfers.slice(1) : []
                                delegate: ColumnLayout {
                                    id: extra
                                    required property var modelData
                                    readonly property bool paused: modelData.state === "Paused"
                                    Layout.fillWidth: true
                                    Rectangle {
                                        Layout.fillWidth: true
                                        Layout.preferredHeight: 1
                                        color: "#16ffffff"
                                    }
                                    RowLayout {
                                        TransferLabel {
                                            text: extra.modelData.collectionTracks || extra.modelData.total || extra.modelData.estimatedTotal
                                                ? Math.round(floating.fraction(extra.modelData) * 100) + "%" : "—"
                                            color: "#c4b8ff"
                                            Layout.preferredWidth: 36
                                            horizontalAlignment: Text.AlignHCenter
                                        }
                                        ColumnLayout {
                                            Layout.fillWidth: true
                                            spacing: 2
                                            TransferLabel {
                                                text: extra.modelData.filename
                                                color: "#eeeaf2"
                                                font.bold: true
                                                Layout.fillWidth: true
                                                elide: Text.ElideRight
                                            }
                                            TransferLabel {
                                                text: floating.status(extra.modelData)
                                                color: "#c5bdce"
                                                font.pixelSize: 11
                                                Layout.fillWidth: true
                                                elide: Text.ElideRight
                                            }
                                        }
                                        WeaveButton {
                                            text: extra.paused ? (extra.modelData.restartRequired ? qsTr("Restart") : qsTr("Resume")) : qsTr("Pause")
                                            iconSource: extra.paused ? "assets/tray-resume.svg" : "assets/tray-pause.svg"
                                            cornerRadius: 18
                                            enabled: extra.paused || ["Queued", "Starting", "Downloading", "RetryWaiting", "Assembling"].includes(extra.modelData.state)
                                            onClicked: floating.transferAction(extra.modelData.id, !extra.paused)
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

