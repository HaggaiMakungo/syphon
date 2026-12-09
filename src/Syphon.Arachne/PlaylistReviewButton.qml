pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic

Button {
    id: button
    property bool primary: false
    property bool quiet: false
    implicitHeight: 29
    leftPadding: 9
    rightPadding: 9
    hoverEnabled: true
    font.pixelSize: 13
    opacity: enabled ? 1 : 0.45
    contentItem: Label {
        text: button.text
        font: button.font
        color: "#eeeaf2"
        verticalAlignment: Text.AlignVCenter
        horizontalAlignment: Text.AlignHCenter
    }
    background: Rectangle {
        radius: 8
        color: button.down ? "#25212e" : button.hovered ? "#3b3547"
            : button.primary ? "#463b61" : button.quiet ? "transparent" : "#302d37"
        border.color: button.visualFocus ? "#c2baff" : button.primary ? "#aa95e3" : "#20ffffff"
    }
}
