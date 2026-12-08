import QtQuick
import QtQuick.Controls.Basic

ScrollBar {
    id: bar
    policy: ScrollBar.AsNeeded
    implicitWidth: 12
    padding: 2
    minimumSize: 0.12
    background: WeaveWell {
        radius: 6
    }
    contentItem: Rectangle {
        implicitWidth: 8
        implicitHeight: 8
        radius: 4
        color: bar.pressed ? "#a39ab8" : "#635a77"
    }
}
