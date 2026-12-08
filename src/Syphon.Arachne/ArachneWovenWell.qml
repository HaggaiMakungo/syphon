import QtQuick

Canvas {
    id: well
    property real radius: height / 2
    property alias color: well.baseColor
    property color baseColor: "#171719"
    property bool lowerHighlight: false
    onWidthChanged: requestPaint()
    onHeightChanged: requestPaint()
    onRadiusChanged: requestPaint()
    onBaseColorChanged: requestPaint()
    onLowerHighlightChanged: requestPaint()
    onPaint: {
        const ctx = getContext("2d")
        ctx.reset()
        if (width <= 0 || height <= 0)
            return

        const corner = Math.min(radius, width / 2, height / 2)
        ctx.beginPath()
        ctx.roundedRect(0, 0, width, height, corner, corner)
        ctx.clip()
        ctx.fillStyle = baseColor
        ctx.fillRect(0, 0, width, height)

        ctx.strokeStyle = "rgba(255,255,255,0.03137255)"
        ctx.lineWidth = 1
        ctx.beginPath()
        for (let x = 0; x < width + height; x += 4 * Math.SQRT2) {
            ctx.moveTo(x, 0)
            ctx.lineTo(x - height, height)
        }
        ctx.stroke()

        const depth = [0.40, 0.29, 0.17, 0.04]
        for (let i = 0; i < depth.length && i * 2 + 1 < Math.min(width, height); ++i) {
            ctx.beginPath()
            const inset = i + 0.5
            const edgeRadius = Math.max(0, corner - inset)
            ctx.roundedRect(inset, inset, width - 2 * inset, height - 2 * inset,
                            edgeRadius, edgeRadius)
            ctx.strokeStyle = "rgba(0,0,0," + depth[i] + ")"
            ctx.lineWidth = 1
            ctx.stroke()
        }

        if (lowerHighlight) {
            ctx.fillStyle = "rgba(255,255,255,0.062745)"
            ctx.fillRect(0, height - 1, width, 1)
        }
    }
}
