import QtQuick
import QtQuick.Window

MouseArea {
    id: dragArea
    objectName: "windowDragArea"
    acceptedButtons: Qt.LeftButton
    z: 1
    property point grabOffset
    property point pressPos
    property bool moving: false
    property bool systemMoveAttempted: false

    onPressed: event => {
        const window = dragArea.Window.window;
        if (!window)
            return;
        moving = false;
        systemMoveAttempted = false;
        pressPos = Qt.point(event.x, event.y);
        const pointer = mapToGlobal(event.x, event.y);
        grabOffset = Qt.point(pointer.x - window.x, pointer.y - window.y);
    }
    onPositionChanged: event => {
        if (!pressed)
            return;
        const window = dragArea.Window.window;
        if (!window)
            return;
        if (!moving) {
            if (Math.abs(event.x - pressPos.x) + Math.abs(event.y - pressPos.y) < 3)
                return;
            moving = true;
        }
        if (!systemMoveAttempted) {
            systemMoveAttempted = true;
            if (window.startSystemMove())
                return;
        }
        const pointer = mapToGlobal(event.x, event.y);
        window.x = Math.round(pointer.x - grabOffset.x);
        window.y = Math.round(pointer.y - grabOffset.y);
    }
    onReleased: {
        moving = false;
        systemMoveAttempted = false;
    }
    onCanceled: {
        moving = false;
        systemMoveAttempted = false;
    }
}
