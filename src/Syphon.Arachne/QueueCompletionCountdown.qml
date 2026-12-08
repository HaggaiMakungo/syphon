pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

FixedFloatingWindow {
    id: countdown
    objectName: "queueCompletionCountdown"
    title: qsTr("Queue completion action")
    designedWidth: 360
    designedHeight: 216
    color: "transparent"
    visible: false
    flags: Qt.Tool | Qt.FramelessWindowHint | Qt.WindowStaysOnTopHint

    property int secondsRemaining: 0
    property int duration: 30
    property double deadline: 0
    signal expired

    function start(seconds: int) {
        duration = Math.max(1, seconds);
        secondsRemaining = duration;
        deadline = Date.now() + duration * 1000;
        show();
        raise();
    }

    function cancel() {
        deadline = 0;
        close();
    }

    onClosing: deadline = 0
    Shortcut {
        sequence: "Escape"
        onActivated: countdown.cancel()
    }
    Timer {
        interval: 200
        repeat: true
        running: countdown.visible && countdown.deadline > 0
        onTriggered: {
            countdown.secondsRemaining = Math.max(0, Math.ceil((countdown.deadline - Date.now()) / 1000));
            if (countdown.secondsRemaining === 0) {
                countdown.cancel();
                countdown.expired();
            }
        }
    }

    FontLoader {
        id: bodyFont
        source: "assets/chivo.ttf"
    }
    FontLoader {
        id: headingFont
        source: "assets/zalandosansexpanded.ttf"
    }

    Item {
        objectName: "countdownSurface"
        anchors.fill: parent
        ArachneSurface {
            anchors.fill: parent
        }
        ColumnLayout {
            anchors.fill: parent
            anchors.margins: 13
            spacing: 10
            RowLayout {
                Layout.fillWidth: true
                Image {
                    source: "assets/syphon-app-32.png"
                    Layout.preferredWidth: 22
                    Layout.preferredHeight: 22
                }
                Label {
                    Layout.fillHeight: true
                    verticalAlignment: Text.AlignVCenter
                    WindowDragArea { anchors.fill: parent }
                    text: countdown.title
                    color: "#eeeaf2"
                    font.family: bodyFont.name
                    font.bold: true
                    Layout.fillWidth: true
                }
                WeaveButton {
                    text: qsTr("Close and cancel")
                    iconSource: "assets/close.svg"
                    compact: true
                    Layout.preferredWidth: 30
                    Layout.preferredHeight: 30
                    onClicked: countdown.cancel()
                }
            }
            Rectangle {
                Layout.fillWidth: true
                Layout.preferredHeight: 1
                color: "#18ffffff"
            }
            Frame {
                Layout.fillWidth: true
                padding: 11
                background: WeaveWell {
                    radius: 10
                    border.color: "#20ffffff"
                }
                contentItem: ColumnLayout {
                    spacing: 8
                    Label {
                        text: qsTr("Your downloads have finished")
                        color: "#eeeaf2"
                        font.family: headingFont.name
                        font.pixelSize: 14
                        font.bold: true
                    }
                    Label {
                        text: qsTr("Syphon will close when the countdown ends.")
                        color: "#c5bdce"
                        font.family: bodyFont.name
                    }
                    RowLayout {
                        ProgressBar {
                            id: meter
                            Layout.fillWidth: true
                            from: 0
                            to: countdown.duration
                            value: countdown.secondsRemaining
                            Accessible.name: qsTr("Seconds remaining")
                            background: Rectangle {
                                implicitHeight: 4
                                radius: 2
                                color: "#393241"
                            }
                            contentItem: Item {
                                Rectangle {
                                    width: parent.width * meter.visualPosition
                                    height: parent.height
                                    radius: 2
                                    color: "#c2b4ff"
                                }
                            }
                        }
                        Label {
                            text: qsTr("%1 s").arg(countdown.secondsRemaining)
                            color: "#c2b4ff"
                            font.family: bodyFont.name
                        }
                    }
                }
            }
            Rectangle {
                Layout.fillWidth: true
                Layout.preferredHeight: 1
                color: "#20ffffff"
            }
            WeaveButton {
                id: cancelAction
                objectName: "cancelQueueCompletionAction"
                Layout.alignment: Qt.AlignRight
                text: qsTr("Cancel action")
                font.family: bodyFont.name
                background: Rectangle {
                    radius: 8
                    color: cancelAction.down ? "#332943" : "#463b61"
                    border.color: cancelAction.visualFocus ? "#c2baff" : "#55ccb6ff"
                }
                onClicked: countdown.cancel()
            }
            Item {
                Layout.fillHeight: true
            }
        }
    }
}
