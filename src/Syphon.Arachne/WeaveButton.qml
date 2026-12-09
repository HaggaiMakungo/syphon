import QtQuick
import QtQuick.Controls.Basic

Button {
    id: control
    property bool flush: false
    property bool matte: false
    property bool primary: false
    property bool compact: false
    property real cornerRadius: compact ? 8 : 9
    property bool selected: false
    property url iconSource: ""

    implicitWidth: iconSource.toString() ? (compact ? 30 : 36) : label.implicitWidth + (compact ? 20 : 24)
    implicitHeight: compact ? 32 : 36
    font.pixelSize: compact ? 12 : 14
    hoverEnabled: true
    Accessible.name: text
    ToolTip.visible: hovered && iconSource.toString() !== "" && text !== ""
    ToolTip.text: text

    contentItem: Item {
        implicitWidth: label.implicitWidth
        implicitHeight: label.implicitHeight
        Image {
            anchors.centerIn: parent
            width: control.iconSource.toString().endsWith("/close.svg") ? 20 : (control.width <= 34 ? 14 : 20)
            height: width
            source: control.iconSource
            visible: source.toString() !== ""
        }
        Text {
            id: label
            anchors.fill: parent
            visible: control.iconSource.toString() === ""
            text: control.text
            color: control.selected ? "#151020" : "#eeeaf2"
            font: control.font
            horizontalAlignment: Text.AlignHCenter
            verticalAlignment: Text.AlignVCenter
        }
    }
    background: Rectangle {
        radius: control.cornerRadius
        color: control.selected ? "#8f85f0"
            : control.down ? (control.primary ? "#27232e" : "#19181d")
            : control.hovered ? (control.primary ? "#534674" : "#39363f")
            : control.primary ? "#463b61"
            : control.flush ? "transparent" : "#29282d"
        gradient: control.matte && !control.selected && !control.primary && !control.down && !control.hovered ? matteGradient : null
        Gradient {
            id: matteGradient
            GradientStop { position: 0; color: "#2d2d30" }
            GradientStop { position: 1; color: "#212124" }
        }
        border.color: control.visualFocus ? "#c2baff"
            : control.primary ? "#aa95e3"
            : control.flush || control.selected ? "transparent" : "#20ffffff"
        border.width: control.visualFocus ? 2 : 1
        opacity: control.enabled ? 1 : 0.45
    }
}
