import QtQuick
import QtQuick.Window

Window {
    id: win
    required property int designedWidth
    required property int designedHeight

    function syncWidth() {
        const w = Math.max(1, designedWidth);
        if (w < minimumWidth)
            minimumWidth = w;
        if (w > maximumWidth)
            maximumWidth = w;
        width = w;
        minimumWidth = w;
        maximumWidth = w;
    }

    function syncHeight() {
        const h = Math.max(1, designedHeight);
        if (h < minimumHeight)
            minimumHeight = h;
        if (h > maximumHeight)
            maximumHeight = h;
        height = h;
        minimumHeight = h;
        maximumHeight = h;
    }

    onDesignedWidthChanged: syncWidth()
    onDesignedHeightChanged: syncHeight()
    Component.onCompleted: {
        syncWidth();
        syncHeight();
    }
}
