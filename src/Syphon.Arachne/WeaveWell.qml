import QtQuick

Item {
    property alias color: stripes.baseColor
    property alias radius: stripes.radius
    property alias border: outline.border

    ArachneWovenWell {
        id: stripes
        anchors.fill: parent
        radius: 16
    }
    Rectangle {
        id: outline
        anchors.fill: parent
        radius: stripes.radius
        color: "transparent"
        border.color: "transparent"
    }
}
