pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

FloatingDialog {
    id: dialog
    objectName: "browserConnectionDialog"
    title: qsTr("Connect your browser")
    anchors.centerIn: parent
    width: Math.min(460, availableScreenWidth - 24)
    padding: 13
    modal: true
    focus: true
    closePolicy: Popup.CloseOnEscape
    background: ArachneSurface {}

    property var request
    property string browser: "Chrome"
    readonly property string address: browser === "Edge" ? "edge://extensions" : "chrome://extensions"
    property string folderPath: ""
    property url folderUrl
    property string feedback: ""
    property string folderError: ""

    onAboutToShow: {
        feedback = "";
        folderPath = "";
        folderUrl = "";
        folderError = "";
        if (!request) {
            folderError = qsTr("Start Syphon with its desktop launcher to access the extension folder.");
            return;
        }
        request((ok, data) => {
            if (ok) {
                folderPath = data.path;
                folderUrl = data.url;
            } else {
                folderError = data.error || qsTr("Syphon could not find the extension folder.");
            }
        });
    }

    function copy(value: string, message: string) {
        clipboard.text = value;
        clipboard.selectAll();
        clipboard.copy();
        feedback = message;
    }

    TextEdit { id: clipboard; visible: false }
    FontLoader { id: headingFont; source: "assets/zalandosansexpanded.ttf" }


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
            anchors.leftMargin: 13
            anchors.rightMargin: 13
            spacing: 7
            Image {
                source: "assets/syphon-app-32.png"
                Layout.preferredWidth: 22
                Layout.preferredHeight: 22
            }
            Label {
                Layout.fillWidth: true
                text: dialog.title
                color: "#eeeaf2"
                font.bold: true
                font.pixelSize: 14
            }
            WeaveButton {
                id: closeButton
                objectName: "browserSetupClose"
                Layout.preferredWidth: 30
                Layout.preferredHeight: 30
                compact: true
                text: qsTr("Close")
                iconSource: "assets/close.svg"
                onClicked: dialog.close()
            }
        }
    }

    contentItem: ColumnLayout {
        spacing: 12
        Label {
            text: qsTr("Set up browser integration")
            color: "#eeeaf2"
            font.family: headingFont.name
            font.bold: true
            font.pixelSize: 16
            Accessible.role: Accessible.Heading
        }
        RowLayout {
            objectName: "browserSetupPicker"
            spacing: 6
            ButtonGroup { id: browserSelection }
            Repeater {
                model: ["Chrome", "Edge"]
                SetupButton {
                    required property string modelData
                    text: modelData
                    checkable: true
                    checked: dialog.browser === modelData
                    ButtonGroup.group: browserSelection
                    onClicked: {
                        dialog.browser = modelData;
                        dialog.feedback = "";
                    }
                }
            }
        }
        Pane {
            Layout.fillWidth: true
            padding: 12
            background: Item {
                ArachneWovenWell { anchors.fill: parent; radius: 10; color: "#19181d" }
                Rectangle {
                    anchors.fill: parent
                    radius: 10
                    color: "transparent"
                    border.color: "#20ffffff"
                }
            }
            contentItem: ColumnLayout {
                spacing: 5
                Label {
                    text: qsTr("%1 setup").arg(dialog.browser)
                    color: "#c2b4ff"
                    font.bold: true
                    font.pixelSize: 13
                }
                Repeater {
                    model: [
                        qsTr("Open %1 in your browser.").arg(dialog.address),
                        qsTr("Turn on Developer mode."),
                        qsTr("Choose Load unpacked and select the Syphon extension folder."),
                        qsTr("Open the Syphon extension and choose Check connection.")
                    ]
                    Label {
                        required property int index
                        required property string modelData
                        Layout.fillWidth: true
                        Layout.leftMargin: 6
                        text: qsTr("%1. %2").arg(index + 1).arg(modelData)
                        color: "#c5bdce"
                        font.pixelSize: 12
                        wrapMode: Text.Wrap
                    }
                }
                Flow {
                    Layout.fillWidth: true
                    Layout.topMargin: 7
                    Layout.preferredHeight: implicitHeight
                    spacing: 6
                    SetupButton {
                        text: qsTr("Copy browser address")
                        onClicked: dialog.copy(dialog.address, qsTr("Browser address copied."))
                    }
                    SetupButton {
                        text: qsTr("Copy extension folder")
                        enabled: dialog.folderPath !== ""
                        onClicked: dialog.copy(dialog.folderPath, qsTr("Extension folder copied."))
                    }
                    SetupButton {
                        text: qsTr("Open extension folder")
                        enabled: dialog.folderPath !== ""
                        onClicked: {
                            if (!Qt.openUrlExternally(dialog.folderUrl))
                                dialog.feedback = qsTr("Syphon could not open the extension folder.");
                        }
                    }
                }
            }
        }
        Label {
            Layout.fillWidth: true
            Layout.minimumHeight: 18
            text: dialog.feedback || dialog.folderError
            color: "#c5bdce"
            font.pixelSize: 12
            wrapMode: Text.Wrap
        }
    }

    component SetupButton: Button {
        id: button

        implicitHeight: 30
        leftPadding: 10
        rightPadding: 10
        font.pixelSize: 12
        hoverEnabled: true
        contentItem: Label {
            text: button.text
            font: button.font
            color: "#eeeaf2"
            opacity: button.enabled ? 1 : 0.5
            verticalAlignment: Text.AlignVCenter
        }
        background: Rectangle {
            radius: 8
            color: button.checked ? "#463b61" : button.down ? "#19181d" : button.hovered ? "#39363f" : "#302e36"
            border.color: button.visualFocus ? "#c2baff" : button.checked ? "#80b29aef" : "#20ffffff"
        }
    }
}

