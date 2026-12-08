pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Window

ComboBox {
    id: dropdown
    implicitHeight: 31
    leftPadding: 10
    rightPadding: 24

    popup.popupType: Popup.Item
    popup.y: height + 4
    popup.padding: 5
    popup.height: Math.min(options.contentHeight + popup.topPadding + popup.bottomPadding,
        dropdown.Window.height - popup.topMargin - popup.bottomMargin)
    popup.background: ArachneWovenWell { radius: 12 }
    popup.contentItem: ListView {
        id: options
        clip: true
        spacing: 2
        model: dropdown.delegateModel
        currentIndex: dropdown.highlightedIndex
        highlightMoveDuration: 0
        ScrollBar.vertical: WeaveScrollBar {
            visible: options.contentHeight > options.height + 0.5
        }
    }
    contentItem: Label {
        text: dropdown.displayText
        font: dropdown.font
        color: dropdown.enabled ? "#eeeaf2" : "#a39baa"
        elide: Text.ElideRight
        verticalAlignment: Text.AlignVCenter
    }
    indicator: Image {
        x: dropdown.width - width - 8
        y: (dropdown.height - height) / 2
        width: 13
        height: 13
        source: dropdown.popup.visible ? "assets/weave-chevron-open.svg" : "assets/weave-chevron.svg"
    }
    background: Rectangle {
        radius: 7
        color: dropdown.down ? "#3b3547" : "#302d37"
        border.color: dropdown.visualFocus ? "#c2baff" : "#20ffffff"
    }
    delegate: ItemDelegate {
        id: option
        required property int index
        width: dropdown.popup.availableWidth
        implicitHeight: 33
        leftPadding: 10
        rightPadding: 10
        hoverEnabled: true
        text: dropdown.textAt(index)
        highlighted: index === dropdown.highlightedIndex
        contentItem: Label {
            text: option.text
            color: option.index === dropdown.currentIndex ? "#c2baff" : "#d8d3df"
            font: dropdown.font
            elide: Text.ElideRight
            verticalAlignment: Text.AlignVCenter
        }
        background: Rectangle {
            radius: 7
            color: option.index === dropdown.currentIndex ? "#302943"
                : option.highlighted || option.hovered ? "#12ffffff" : "transparent"
        }
    }
}
