pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import QtQuick.Window

FixedFloatingWindow {
    id: tray
    objectName: "syphonTrayMenu"
    title: qsTr("Syphon tray")
    flags: Qt.Tool | Qt.FramelessWindowHint | Qt.WindowStaysOnTopHint
    color: "transparent"
    designedWidth: 250
    designedHeight: 278
    visible: false

    property bool pausable: false
    property bool resumable: false
    property int activeCount: 0
    property int pausedCount: 0
    signal showTransfersRequested()
    signal openRequested()
    signal pauseRequested()
    signal resumeRequested()
    signal exitRequested()

    function showAt(anchor: rect) {
        const desktop = Qt.application.screens.find(display =>
            anchor.x >= display.virtualX && anchor.x < display.virtualX + display.width
            && anchor.y >= display.virtualY && anchor.y < display.virtualY + display.height)
            || Qt.application.screens[0];
        const left = desktop.virtualX;
        const top = desktop.virtualY;
        const right = left + desktop.desktopAvailableWidth;
        const bottom = top + desktop.desktopAvailableHeight;
        const hasAnchor = anchor.width > 0 && anchor.height > 0;
        const anchorRight = hasAnchor ? anchor.x + anchor.width : right;
        const anchorTop = hasAnchor ? anchor.y : bottom;
        const preferredTop = anchorTop - height - 8 >= top
            ? anchorTop - height - 8 : anchor.y + anchor.height + 8;
        x = Math.max(left, Math.min(anchorRight - width, right - width));
        y = Math.max(top, Math.min(preferredTop, bottom - height));
        show();
        raise();
        requestActivate();
        openButton.forceActiveFocus(Qt.OtherFocusReason);
    }

    onActiveChanged: {
        if (!active && visible)
            close();
    }

    Shortcut { sequence: "Escape"; onActivated: tray.close() }
    FontLoader { id: bodyFont; source: "assets/chivo.ttf" }
    FontLoader { id: headingFont; source: "assets/zalandosansexpanded.ttf" }

    Item {
        objectName: "traySurface"
        anchors.fill: parent

        ArachneSurface { anchors.fill: parent }

        ColumnLayout {
            anchors.fill: parent
            anchors.margins: 16
            spacing: 14

            RowLayout {
                spacing: 7
                Rectangle { Layout.preferredWidth: 2; Layout.fillHeight: true; color: "#9989ef" }
                Item { Layout.preferredWidth: 3 }
                Image {
                    source: "assets/syphon-app-32.png"
                    Layout.preferredWidth: 19
                    Layout.preferredHeight: 19
                }
                Label {
                    Layout.fillWidth: true
                    Layout.fillHeight: true
                    verticalAlignment: Text.AlignVCenter
                    WindowDragArea { anchors.fill: parent }
                    text: qsTr("%1 active · %2 paused").arg(tray.activeCount).arg(tray.pausedCount)
                    color: "#eeeaf2"
                    font.family: headingFont.name
                    font.pixelSize: 16
                    font.weight: Font.DemiBold
                    Accessible.role: Accessible.Heading
                }
            }

            Pane {
                Layout.fillWidth: true
                padding: 4
                background: ArachneWovenWell { radius: 12 }
                contentItem: ColumnLayout {
                    spacing: 4
                    TrayCommand {
                        id: openButton
                        text: qsTr("Open Downloads")
                        glyph: "open"
                        raised: true
                        onClicked: { tray.close(); tray.openRequested() }
                    }
                    TrayCommand {
                        text: qsTr("Show floating downloads")
                        glyph: "open"
                        onClicked: { tray.close(); tray.showTransfersRequested() }
                    }
                    TrayCommand {
                        text: qsTr("Pause all")
                        glyph: "pause"
                        enabled: tray.pausable
                        onClicked: { tray.close(); tray.pauseRequested() }
                    }
                    TrayCommand {
                        text: qsTr("Resume all")
                        glyph: "resume"
                        enabled: tray.resumable
                        onClicked: { tray.close(); tray.resumeRequested() }
                    }
                    Rectangle {
                        Layout.fillWidth: true
                        Layout.preferredHeight: 1
                        color: "#20ffffff"
                    }
                    TrayCommand {
                        text: qsTr("Quit Syphon")
                        glyph: "exit"
                        textColor: "#f0bfc9"
                        onClicked: { tray.close(); tray.exitRequested() }
                    }
                }
            }
        }
    }

    component TrayCommand: Button {
        id: command
        required property string glyph
        property bool raised: false
        property color textColor: "#eeeaf2"
        Layout.fillWidth: true
        implicitHeight: 34
        leftPadding: 9
        rightPadding: 9
        hoverEnabled: true
        contentItem: RowLayout {
            spacing: 8
            Image {
                source: "assets/tray-" + command.glyph + ".svg"
                Layout.preferredWidth: 15
                Layout.preferredHeight: 15
                opacity: command.enabled ? 1 : 0.45
            }
            Label {
                Layout.fillWidth: true
                text: command.text
                font.family: bodyFont.name
                font.pixelSize: 12
                color: command.textColor
                opacity: command.enabled ? 1 : 0.45
            }
        }
        background: Rectangle {
            radius: 8
            color: command.raised || command.hovered || command.visualFocus ? "#29292c" : "#19191d"
            gradient: command.raised || command.hovered || command.visualFocus ? raisedFill : null
            border.color: command.visualFocus ? "#c2baff" : "transparent"
            Gradient {
                id: raisedFill
                GradientStop { position: 0; color: "#29292c" }
                GradientStop { position: 1; color: "#202022" }
            }
        }
    }
}

