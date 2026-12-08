import QtQuick
import QtQuick.Controls.Basic

MenuItem {
    id: option
    implicitHeight: 33
    leftPadding: 10
    rightPadding: 10
    hoverEnabled: true
    indicator: null

    contentItem: Text {
        text: option.text
        font: option.font
        color: !option.enabled ? "#a39baa" : option.checked ? "#c2baff" : "#d8d3df"
        verticalAlignment: Text.AlignVCenter
    }
    background: Rectangle {
        radius: 7
        color: option.checked ? "#302943" : option.highlighted || option.hovered ? "#12ffffff" : "transparent"
    }
}
