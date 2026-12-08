pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Window
FloatingDialog {
    id: dialog
    objectName: "refreshDownloadLinkDialog"
    anchors.centerIn: parent
    width: Math.min(520, availableScreenWidth - 24)
    padding: 0
    modal: true
    focus: true
    closePolicy: Popup.CloseOnEscape
    onOpened: acknowledge.forceActiveFocus(Qt.PopupFocusReason)
    title: "Refresh expired link"
    property string filename: ""
    FontLoader { id: bodyFont; source: "assets/chivo.ttf" }
    FontLoader { id: headingFont; source: "assets/zalandosansexpanded.ttf" }
    font.family: bodyFont.name
    font.pixelSize: 14
    background: ArachneSurface {}
    header: Item {
        WindowDragArea { anchors.fill: parent; anchors.rightMargin: 56 }
        height: 48
        implicitHeight: 48
        Rectangle {
            anchors.bottom: parent.bottom
            width: parent.width
            height: 1
            color: "#18ffffff"
        }
        Label { x: 14; anchors.verticalCenter: parent.verticalCenter; text: dialog.title; font.family: dialog.font.family; font.pixelSize: 13; font.weight: Font.DemiBold; color: "#eeeaf2" }
        WeaveButton {
            id: closeButton
            anchors.right: parent.right
            anchors.rightMargin: 14
            anchors.verticalCenter: parent.verticalCenter
            width: 30
            height: 30
            compact: true
            text: "Close"
            iconSource: "assets/close.svg"
            onClicked: dialog.close()
        }
    }
    contentItem: Item {
        implicitHeight: copy.implicitHeight + 28
        Rectangle { x: 20; y: 14; width: 2; height: copy.implicitHeight; color: "#9989ef" }
        Column {
            id: copy
            x: 34
            y: 14
            width: parent.width - 54
            spacing: 9
            Text {
                width: parent.width
                text: dialog.filename
                Accessible.role: Accessible.Heading
                font.family: headingFont.name
                font.pixelSize: 17
                font.weight: Font.DemiBold
                lineHeightMode: Text.FixedHeight
                lineHeight: 24
                color: "#eeeaf2"
                wrapMode: Text.WrapAnywhere
            }
            Repeater {
                model: ["The saved link no longer gives Syphon access to this file. Reopen the download page in your browser, sign in if needed, and send the same direct link to Syphon again.", "Your downloaded parts are still saved."]
                Text {
                    required property string modelData
                    width: copy.width
                    text: modelData
                    font: dialog.font
                    color: "#c5bdce"
                    wrapMode: Text.Wrap
                    lineHeightMode: Text.FixedHeight
                    lineHeight: 21
                }
            }
        }
    }
    footer: Item {
        height: 68
        implicitHeight: 68
        Rectangle { x: 20; width: parent.width - 40; height: 1; color: "#22ffffff" }
        WeaveButton {
            id: acknowledge
            anchors.right: parent.right
            anchors.rightMargin: 20
            y: 11
            height: 39
            width: 66
            text: "Got it"
            matte: true
            cornerRadius: 8
            onClicked: dialog.close()
        }
    }
}

