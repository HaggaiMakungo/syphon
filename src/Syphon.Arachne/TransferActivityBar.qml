import QtQuick

Item {
    id: activity
    implicitHeight: 6
    implicitWidth: 80
    readonly property bool reducedMotion: Qt.application.arguments.includes("--reduce-motion")
    Accessible.name: qsTr("Checking transfer")

    Rectangle {
        anchors.fill: parent
        radius: height / 2
        color: "#393345"
    }
    Rectangle {
        id: marker
        x: activity.reducedMotion ? (activity.width - width) / 2 : 0
        width: activity.width * 0.22
        height: activity.height
        radius: height / 2
        color: "#a99af4"

        SequentialAnimation on x {
            running: activity.visible && !activity.reducedMotion
            loops: Animation.Infinite
            NumberAnimation { from: 0; to: activity.width - marker.width; duration: 850; easing.type: Easing.InOutSine }
            NumberAnimation { from: activity.width - marker.width; to: 0; duration: 850; easing.type: Easing.InOutSine }
        }
    }
}
