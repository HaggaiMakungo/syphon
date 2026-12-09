pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Window

Dialog {
    id: dialog
    property var ownerWindow: null
    property bool useFloatingHost: true
    property real hostHeight: implicitHeight
    readonly property real availableScreenWidth: ownerWindow
        ? Math.min(ownerWindow.contentItem.Screen.width, ownerWindow.contentItem.Screen.desktopAvailableWidth) : 800
    readonly property real availableScreenHeight: ownerWindow
        ? Math.min(ownerWindow.contentItem.Screen.height, ownerWindow.contentItem.Screen.desktopAvailableHeight) : 600

    popupType: Popup.Item
    x: useFloatingHost && floatingWindow ? 0 : (parent ? Math.round((parent.width - width) / 2) : 0)
    y: useFloatingHost && floatingWindow ? 0 : (parent ? Math.round((parent.height - height) / 2) : 0)
    height: useFloatingHost && floatingWindow ? floatingWindow.height : implicitHeight
    parent: floatingWindow ? floatingWindow.contentItem : ownerWindow?.contentItem ?? null
    dim: false
    focus: true
    closePolicy: Popup.CloseOnEscape

    function present() {
        if (useFloatingHost) {
            if (!floatingWindow)
                floatingWindow = hostComponent.createObject(ownerWindow);
            floatingWindow.centerOnOwner();
            floatingWindow.show();
        }
        open();
    }

    onOpened: {
        if (useFloatingHost)
            floatingWindow.requestActivate();
    }
    onClosed: {
        if (useFloatingHost)
            floatingWindow.hide();
    }

    property Window floatingWindow
    Component {
        id: hostComponent
        FixedFloatingWindow {
            title: dialog.title
            transientParent: null
            flags: Qt.Tool | Qt.FramelessWindowHint
            color: "transparent"
            designedWidth: Math.round(dialog.width)
            designedHeight: Math.round(Math.min(dialog.hostHeight, dialog.availableScreenHeight - 24))
            onClosing: event => {
                event.accepted = false;
                dialog.close();
            }

            function centerOnOwner() {
                const owner = dialog.ownerWindow;
                if (!owner)
                    return;
                const screen = owner.contentItem.Screen;
                const left = screen.virtualX;
                const top = screen.virtualY;
                const centeredX = owner.x + (owner.width - width) / 2;
                const centeredY = owner.y + (owner.height - height) / 2;
                x = Math.round(Math.max(left, Math.min(centeredX, left + dialog.availableScreenWidth - width)));
                y = Math.round(Math.max(top, Math.min(centeredY, top + dialog.availableScreenHeight - height)));
            }
        }
    }

}
