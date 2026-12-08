pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

FloatingDialog {
    id: decision
    width: Math.min(430, availableScreenWidth - 24)
    padding: 0
    property string message
    property string rememberLabel
    property string secondaryLabel: qsTr("Cancel")
    property string primaryLabel
    signal decided(bool primary, bool remember)

    background: ArachneSurface {}
    FontLoader { id: bodyFont; source: "assets/chivo.ttf" }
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
                text: decision.title
                color: "#eeeaf2"
                font.family: bodyFont.name
                font.bold: true
            }
            WeaveButton {
                Layout.preferredWidth: 30
                Layout.preferredHeight: 30
                compact: true
                text: qsTr("Close")
                iconSource: "assets/close.svg"
                onClicked: decision.close()
            }
        }
    }

    contentItem: Item {
        implicitHeight: decisionContent.implicitHeight + 36
        ColumnLayout {
            id: decisionContent
            anchors.fill: parent
            anchors.margins: 18
            spacing: 14
            Frame {
                id: messageWell
                objectName: "decisionMessageWell"
                Layout.fillWidth: true
                padding: 12
                background: WeaveWell { radius: 12 }
                contentItem: Label {
                    width: parent.width
                    text: decision.message
                    textFormat: Text.PlainText
                    color: "#eeeaf2"
                    font.family: bodyFont.name
                    wrapMode: Text.Wrap
                }
            }
            CheckBox {
                id: rememberChoice
                objectName: "decisionRememberChoice"
                visible: decision.rememberLabel !== ""
                Layout.fillWidth: true
                text: decision.rememberLabel
                spacing: 9
                font.family: bodyFont.name
                indicator: Rectangle {
                    x: rememberChoice.leftPadding
                    y: (rememberChoice.height - height) / 2
                    width: 17
                    height: 17
                    radius: 3
                    color: rememberChoice.checked ? "#8f85f0" : "#232227"
                    border.width: 1
                    border.color: rememberChoice.checked ? "#aaa0ff" : "#78727f"
                    Text {
                        anchors.centerIn: parent
                        text: "✓"
                        color: "#171322"
                        font.bold: true
                        visible: rememberChoice.checked
                    }
                }
                contentItem: Text {
                    text: rememberChoice.text
                    leftPadding: rememberChoice.indicator.width + rememberChoice.spacing
                    color: "#eeeaf2"
                    font: rememberChoice.font
                    verticalAlignment: Text.AlignVCenter
                    wrapMode: Text.Wrap
                }
                background: Rectangle {
                    radius: 6
                    color: "transparent"
                    border.width: rememberChoice.visualFocus ? 1 : 0
                    border.color: "#c2baff"
                }
            }
            RowLayout {
                Layout.fillWidth: true
                Item { Layout.fillWidth: true }
                WeaveButton {
                    matte: true
                    text: decision.secondaryLabel
                    onClicked: decision.choose(false)
                }
                WeaveButton {
                    primary: true
                    text: decision.primaryLabel
                    onClicked: decision.choose(true)
                }
            }
        }
    }

    onAboutToShow: rememberChoice.checked = false
    function choose(primary: bool) {
        const remember = rememberChoice.checked;
        close();
        decided(primary, remember);
    }
}
