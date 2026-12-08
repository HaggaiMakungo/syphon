pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

ColumnLayout {
    id: review
    objectName: "youtubePlaylistReview"
    spacing: 8

    required property string sourceUrl
    required property var request
    property real listHeightLimit: 180
    property string reviewId: ""
    property string title: ""
    property var videos: []
    property var positions: []
    property bool loading: false
    property string message: ""
    property int generation: 0
    readonly property int available: videos.filter(video => video.available).length
    readonly property string outputFormat: format.currentValue ?? "best"

    function reset() {
        generation++;
        loading = false;
        reviewId = "";
        title = "";
        videos = [];
        positions = [];
        message = "";
        format.currentIndex = 0;
    }

    function load() {
        const attempt = ++generation;
        loading = true;
        message = "";
        request("POST", "/youtube/playlist", {url: sourceUrl}, (ok, result) => {
            if (attempt !== generation)
                return;
            loading = false;
            if (!ok) {
                message = result.error || qsTr("Could not review this playlist.");
                return;
            }
            reviewId = result.id;
            title = result.title;
            videos = result.videos;
            selectAll();
        });
    }

    function selectAll() {
        positions = videos.filter(video => video.available).map(video => video.position);
    }

    function duration(seconds: real): string {
        const whole = Math.floor(seconds);
        return Math.floor(whole / 60) + ":" + String(whole % 60).padStart(2, "0");
    }

    PlaylistReviewButton {
        visible: !review.reviewId
        enabled: !review.loading
        text: review.loading ? qsTr("Loading playlist…") : qsTr("Review playlist")
        onClicked: review.load()
    }
    Label {
        visible: review.message !== ""
        text: review.message
        color: "#ffb8c2"
        wrapMode: Text.Wrap
        Layout.fillWidth: true
    }
    ColumnLayout {
        visible: review.reviewId !== ""
        Layout.fillWidth: true
        spacing: 8
        RowLayout {
            Layout.fillWidth: true
            spacing: 9
            Rectangle { Layout.preferredWidth: 2; Layout.fillHeight: true; color: "#9989ef" }
            ColumnLayout {
                Layout.fillWidth: true
                spacing: 4
                Label {
                    text: review.title
                    color: "#eeeaf2"
                    font.family: heading.name
                    font.pixelSize: 15
                    font.bold: true
                    Layout.fillWidth: true
                    elide: Text.ElideRight
                    Accessible.role: Accessible.Heading
                    FontLoader { id: heading; source: "assets/zalandosansexpanded.ttf" }
                }
                Label {
                    text: qsTr("%1 videos · %2 unavailable").arg(review.videos.length).arg(review.videos.length - review.available)
                    color: "#c5bdce"
                }
            }
        }
        RowLayout {
            Layout.fillWidth: true
            Label {
                text: qsTr("%1 of %2 available selected").arg(review.positions.length).arg(review.available)
                color: "#c2b4ff"
                Layout.fillWidth: true
                wrapMode: Text.Wrap
            }
            PlaylistReviewButton { text: qsTr("Select all"); enabled: review.available > 0; onClicked: review.selectAll() }
            PlaylistReviewButton { text: qsTr("Clear selection"); enabled: review.positions.length > 0; onClicked: review.positions = [] }
        }
        ListView {
            id: entries
            Layout.fillWidth: true
            Layout.preferredHeight: Math.min(review.listHeightLimit, count * 33)
            visible: count > 0
            clip: true
            model: review.videos
            boundsBehavior: Flickable.StopAtBounds
            WeaveWell { anchors.fill: parent; radius: 9; z: -1 }
            ScrollBar.vertical: WeaveScrollBar {
                visible: entries.visible && entries.contentHeight > entries.height + 0.5
            }
            delegate: CheckBox {
                id: choice
                required property var modelData
                width: entries.width - 16
                height: 33
                leftPadding: 31
                rightPadding: 8
                enabled: modelData.available
                checked: review.positions.includes(modelData.position)
                Accessible.name: qsTr("%1. %2").arg(modelData.position).arg(modelData.title)
                Accessible.description: modelData.available ? "" : qsTr("Unavailable")
                onToggled: review.positions = checked
                    ? review.positions.concat(modelData.position) : review.positions.filter(position => position !== modelData.position)
                onActiveFocusChanged: {
                    if (activeFocus)
                        entries.positionViewAtIndex(modelData.position - 1, ListView.Contain);
                }
                palette.windowText: "#eeeaf2"
                palette.highlight: "#9989ef"
                indicator: Rectangle {
                    x: 8
                    anchors.verticalCenter: parent.verticalCenter
                    width: 13
                    height: 13
                    radius: 3
                    color: choice.checked ? "#9989ef" : "#232227"
                    border.color: choice.visualFocus ? "#c2baff" : "#9989ef"
                    opacity: choice.enabled ? 1 : 0.45
                    Text { anchors.centerIn: parent; text: "✓"; visible: choice.checked; color: "#171719" }
                }
                background: Rectangle {
                    color: choice.checked ? "#09ffffff" : "transparent"
                    Rectangle {
                        anchors.bottom: parent.bottom
                        width: parent.width
                        height: 1
                        color: "#12ffffff"
                    }
                }
                contentItem: RowLayout {
                    spacing: 6
                    Label { text: choice.modelData.position; color: "#c5bdce" }
                    Label {
                        Layout.fillWidth: true
                        text: choice.modelData.title
                        color: "#eeeaf2"
                        elide: Text.ElideRight
                    }
                    Label {
                        text: !choice.modelData.available ? qsTr("Unavailable")
                            : choice.modelData.duration ? review.duration(choice.modelData.duration) : ""
                        color: "#c5bdce"
                    }
                }
            }
        }
        RowLayout {
            Label { text: qsTr("Format"); color: "#c5bdce" }
            WeaveDropdown {
                id: format
                objectName: "youtubePlaylistFormat"
                Layout.preferredWidth: 188
                Accessible.name: qsTr("Playlist format")
                textRole: "label"
                valueRole: "format"
                model: [
                    {label: qsTr("Video · Best available"), format: "best"},
                    {label: qsTr("Video · Up to 1080p"), format: "1080"},
                    {label: qsTr("Audio · MP3"), format: "mp3"}
                ]
            }
        }
    }
}
