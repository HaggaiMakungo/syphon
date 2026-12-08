pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Effects

Rectangle {
    id: surface
    property color topColor: "#29292c"
    property color bottomColor: "#202022"
    radius: 20
    border.width: 1
    border.color: "#595460"
    gradient: Gradient {
        GradientStop { position: 0; color: surface.topColor }
        GradientStop { position: 1; color: surface.bottomColor }
    }

    Canvas {
        id: rimCanvas
        anchors.fill: parent
        onWidthChanged: requestPaint()
        onHeightChanged: requestPaint()
        Connections {
            target: surface
            function onRadiusChanged() { rimCanvas.requestPaint() }
        }
        onPaint: {
            const ctx = getContext("2d")
            ctx.reset()
            if (width <= 0 || height <= 0)
                return
            const corner = Math.min(surface.radius, width / 2, height / 2)
            ctx.beginPath()
            ctx.roundedRect(0, 0, width, height, corner, corner)
            ctx.clip()
            const stop = Math.min(0.49, corner / height)
            const rim = ctx.createLinearGradient(0, 0, 0, height)
            rim.addColorStop(0, "rgba(255,255,255,0.13)")
            rim.addColorStop(stop, "rgba(255,255,255,0)")
            rim.addColorStop(1 - stop, "rgba(0,0,0,0)")
            rim.addColorStop(1, "rgba(0,0,0,0.31)")
            ctx.strokeStyle = rim
            ctx.lineWidth = 2
            ctx.stroke()
            ctx.fillStyle = "rgba(255,255,255,0.015)"
            ctx.fillRect(0, 1, width, 1)
            ctx.fillStyle = "rgba(0,0,0,0.10)"
            ctx.fillRect(0, height - 2, width, 1)
        }
    }

    Rectangle {
        id: grainMask
        anchors.fill: parent
        radius: surface.radius
        visible: false
        layer.enabled: true
    }
    Image {
        anchors.fill: parent
        source: "assets/arachne-grain.png"
        fillMode: Image.Tile
        opacity: 0.07
        layer.enabled: true
        layer.effect: MultiEffect {
            maskEnabled: true
            maskSource: grainMask
        }
    }
}
