pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

ColumnLayout {
    id: review
    property var task
    property var inspected
    property bool pending: false
    property alias trackIndex: track.currentIndex
    property alias youtubeText: youtube.text
    property alias spotifyText: spotify.text
    signal compareRequested(string title, string videoUrl, string sourceUrl)
    signal approvalRequested(string reviewId)
    signal openRequested(string url)
    signal edited()
    spacing: 12

    function duration(seconds: real): string {
        const value = Math.max(0, Math.round(seconds))
        return Math.floor(value / 60) + ":" + String(value % 60).padStart(2, "0")
    }
    readonly property bool needsSource: !task?.sourceUrl && !task?.failedTrackTitles?.includes(track.currentText)
    readonly property bool validVideo: /^https:\/\/(www\.youtube\.com|youtube\.com|m\.youtube\.com|youtu\.be)(\/|$)/i.test(youtube.text.trim())

    component Copy: Text {
        color: "#c5bdce"
        font.family: bodyFont.name
        font.pixelSize: 14
        wrapMode: Text.Wrap
        lineHeightMode: Text.FixedHeight
        lineHeight: 21
    }
    FontLoader { id: bodyFont; source: "assets/chivo.ttf" }
    FontLoader { id: headingFont; source: "assets/zalandosansexpanded.ttf" }

    Rectangle {
        Layout.fillWidth: true
        implicitHeight: trackCopy.implicitHeight + 24
        color: "#1d1c20"
        radius: 12
        Column {
            id: trackCopy
            x: 12
            y: 12
            width: parent.width - 24
            spacing: 4
            Copy {
                width: parent.width
                text: track.currentText
                color: "#eeeaf2"
                font.family: headingFont.name
                font.pixelSize: 17
                font.weight: Font.DemiBold
                lineHeight: 24
            }
            Copy {
                width: parent.width
                visible: text !== ""
                text: review.task?.artist ? review.task.artist + (review.task.album ? " \u00b7 " + review.task.album : "") : review.task?.filename ?? ""
            }
            Copy {
                visible: review.inspected !== null && review.inspected !== undefined
                font.pixelSize: 13
                color: "#b6afbf"
                text: "Spotify duration \u00b7 " + review.duration((review.inspected?.durationMs ?? 0) / 1000)
            }
        }
    }
    WeaveDropdown {
        id: track
        objectName: "reviewTrackSelector"
        Layout.fillWidth: true
        visible: count > 1
        model: review.task?.unmatched ?? []
        onCurrentIndexChanged: review.edited()
        font.family: bodyFont.name
    }
    Item {
        Layout.fillWidth: true
        implicitHeight: instructions.implicitHeight
        Rectangle { width: 2; height: parent.height; color: "#9989ef" }
        Copy {
            id: instructions
            x: 14
            width: parent.width - 14
            text: "Choose a YouTube version for this track. Compare its duration before adding it to the download."
        }
    }
    TextField {
        id: spotify
        objectName: "reviewSpotifySource"
        Layout.fillWidth: true
        visible: review.needsSource
        placeholderText: "Original Spotify album or playlist link"
        color: "#eeeaf2"
        placeholderTextColor: "#b6afbf"
        font.family: bodyFont.name
        font.pixelSize: 14
        selectByMouse: true
        background: WeaveWell {
            radius: 8
            border.color: spotify.activeFocus ? "#c2baff" : "#1cffffff"
        }
        onTextChanged: review.edited()
    }
    ArachneWovenWell {
        Layout.fillWidth: true
        implicitHeight: 51
        radius: 12
        RowLayout {
            anchors.fill: parent
            anchors.margins: 5
            spacing: 8
            TextField {
                id: youtube
                objectName: "reviewYoutubeLink"
                Layout.fillWidth: true
                Layout.minimumWidth: 0
                Layout.preferredHeight: 41
                color: "#eeeaf2"
                placeholderTextColor: "#b6afbf"
                placeholderText: "https://www.youtube.com/watch?v=\u2026"
                font.family: bodyFont.name
                font.pixelSize: 14
                selectByMouse: true
                Accessible.name: "YouTube link"
                background: Item {}
                onTextChanged: review.edited()
            }
            WeaveButton {
                objectName: "compareTrackDurations"
                text: "Compare durations"
                primary: true
                cornerRadius: 8
                implicitWidth: 154
                implicitHeight: 39
                enabled: !review.pending && review.validVideo && track.currentIndex >= 0 && (!review.needsSource || spotify.text.trim() !== "")
                onClicked: review.compareRequested(track.currentText, youtube.text.trim(), spotify.text.trim())
            }
        }
    }
    ColumnLayout {
        visible: !!review.inspected
        Layout.fillWidth: true
        spacing: 10
        Layout.leftMargin: 12
        Layout.rightMargin: 12
        Copy { text: review.inspected?.videoTitle ?? ""; color: "#eeeaf2"; Layout.fillWidth: true }
        RowLayout {
            Layout.fillWidth: true
            spacing: 8
            Repeater {
                model: ["Spotify", "YouTube"]
                Rectangle {
                    id: durationTile
                    required property string modelData
                    Layout.fillWidth: true
                    implicitHeight: 79
                    radius: 9
                    color: "#1d1c20"
                    Column {
                        x: 10
                        y: 10
                        spacing: 4
                        Copy { text: durationTile.modelData; font.pixelSize: 13 }
                        Copy {
                            text: review.duration(durationTile.modelData === "Spotify" ? (review.inspected?.durationMs ?? 0) / 1000 : review.inspected?.videoSeconds ?? 0)
                            color: "#eeeaf2"
                            font.pixelSize: 20
                            font.weight: Font.Bold
                        }
                    }
                }
            }
        }
        Copy {
            font.pixelSize: 13
            text: {
                const delta = Math.round((review.inspected?.videoSeconds ?? 0) - (review.inspected?.durationMs ?? 0) / 1000)
                return delta === 0 ? "Same duration" : Math.abs(delta) + (delta > 0 ? " seconds longer" : " seconds shorter")
            }
        }
    }
    Rectangle { visible: !!review.inspected; Layout.fillWidth: true; implicitHeight: 1; color: "#24ffffff" }
    RowLayout {
        visible: !!review.inspected
        Layout.fillWidth: true
        Layout.bottomMargin: 4
        Item { Layout.fillWidth: true }
        WeaveButton {
            text: "Open on YouTube"
            flush: true
            onClicked: review.openRequested(review.inspected.video)
        }
        WeaveButton {
            objectName: "approveTrackVersion"
            text: "Use this version"
            enabled: !review.pending
            background: Rectangle { radius: 8; color: "#35313e" }
            onClicked: review.approvalRequested(review.inspected.id)
        }
    }
}

