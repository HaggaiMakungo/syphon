pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import QtQuick.Window
import QtCore

FloatingDialog {
    id: updates
    objectName: "updateWindows"
    property var request
    property var release: null
    property string message: ""
    property bool checking: false
    property bool readingProgress: false
    property bool showRelease: false
    property bool showProgress: false
    property string stage: "idle"
    property int percent: 0
    property bool canInstall: true
    property bool canPrompt: true
    property bool connected: false
    property string offeredTag: ""
    property bool pendingOffer: false
    property bool installing: false
    property bool installRequested: false
    signal installCommitted()

    onCanPromptChanged: showOffer()
    onCanInstallChanged: applyReadyUpdate()
    readonly property bool downloading: stage === "downloading" || stage === "verifying" || installing

    title: showRelease || showProgress ? qsTr("Syphon update") : qsTr("Updates and support")
    modal: true
    focus: true
    anchors.centerIn: parent
    width: Math.min(showProgress ? 360 : 420, availableScreenWidth - 24)
    padding: 12
    closePolicy: Popup.CloseOnEscape
    background: ArachneSurface {}

    property url preferencesLocation: StandardPaths.writableLocation(StandardPaths.AppConfigLocation) + "/syphon-arachne.ini"
    Settings {
        id: preferences
        location: updates.preferencesLocation
        category: "updates"
        property string skippedVersion: ""
    }
    FontLoader {
        id: bodyFont
        source: "assets/chivo.ttf"
    }
    font.family: bodyFont.name
    font.pixelSize: 12

    onOpened: {
        if (showProgress)
            readProgress();
    }
    onClosed: {
        showRelease = false;
        if (!downloading && !(stage === "ready" && installRequested))
            showProgress = false;
    }

    header: Item {
        WindowDragArea { anchors.fill: parent; anchors.rightMargin: 56 }
        implicitHeight: 48
        Rectangle {
            anchors.bottom: parent.bottom
            width: parent.width
            height: 1
            color: "#18ffffff"
        }
        RowLayout {
            anchors.fill: parent
            anchors.leftMargin: 14
            anchors.rightMargin: 14
            spacing: 8
            Image {
                source: "assets/syphon-app-32.png"
                Layout.preferredWidth: 22
                Layout.preferredHeight: 22
            }
            Label {
                text: updates.title
                color: "#eeeaf2"
                font.bold: true
                Layout.fillWidth: true
            }
            WeaveButton {
                text: qsTr("Close")
                iconSource: "assets/close.svg"
                compact: true
                Layout.preferredWidth: 30
                Layout.preferredHeight: 30
                onClicked: updates.close()
            }
        }
    }

    contentItem: ColumnLayout {
        spacing: 10
        Label {
            visible: !updates.showRelease && !updates.showProgress
            text: qsTr("Check GitHub Releases for a newer version of Syphon.")
            color: "#c5bdce"
            wrapMode: Text.Wrap
            Layout.fillWidth: true
        }
        UpdateButton {
            visible: !updates.showRelease && !updates.showProgress
            text: updates.checking ? qsTr("Checking…") : qsTr("Check for updates now")
            enabled: !updates.checking
            onClicked: updates.check(false)
        }
        Frame {
            visible: updates.showRelease && !updates.showProgress
            Layout.fillWidth: true
            padding: 12
            background: WeaveWell {
                radius: 10
                border.color: "#20ffffff"
            }
            contentItem: ColumnLayout {
                spacing: 7
                Label {
                    text: qsTr("Syphon %1 is available").arg(updates.release?.tag ?? "")
                    font.pixelSize: 15
                    font.bold: true
                    color: "#eeeaf2"
                    Layout.fillWidth: true
                    wrapMode: Text.Wrap
                }
                Label {
                    text: qsTr("Release notes")
                    font.bold: true
                    color: "#c2b4ff"
                }
                ScrollView {
                    id: notesScroll
                    Layout.fillWidth: true
                    Layout.preferredHeight: Math.min(112, notes.contentHeight)
                    rightPadding: 16
                    contentWidth: availableWidth
                    clip: true
                    ScrollBar.horizontal.policy: ScrollBar.AlwaysOff
                    ScrollBar.vertical: WeaveScrollBar {
                        parent: notesScroll
                        anchors.right: notesScroll.right
                        anchors.top: notesScroll.top
                        anchors.bottom: notesScroll.bottom
                        visible: notesScroll.visible && notes.contentHeight > notesScroll.availableHeight + 0.5
                    }
                    TextArea {
                        id: notes
                        width: notesScroll.availableWidth
                        text: updates.release?.notes || qsTr("No release notes provided.")
                        color: "#c5bdce"
                        textFormat: TextEdit.PlainText
                        wrapMode: TextEdit.Wrap
                        readOnly: true
                        padding: 0
                        background: Item {}
                    }
                }
            }
        }
        Label {
            visible: updates.showRelease && !updates.showProgress && !!updates.release?.installer
            text: qsTr("Syphon downloads and verifies the installer before installation.")
            color: "#c5bdce"
            Layout.fillWidth: true
            wrapMode: Text.Wrap
        }
        Frame {
            visible: updates.showProgress
            Layout.fillWidth: true
            padding: 12
            background: WeaveWell {
                radius: 10
                border.color: "#20ffffff"
            }
            contentItem: ColumnLayout {
                spacing: 8
                RowLayout {
                    Label {
                        Layout.fillWidth: true
                        text: updates.stage === "verifying" ? qsTr("Verifying installer") : updates.stage === "ready" ? qsTr("Preparing to install") : updates.stage === "cancelled" ? qsTr("Download cancelled") : updates.stage === "failed" ? qsTr("Update download failed") : qsTr("Downloading update")
                        color: "#eeeaf2"
                        font.bold: true
                    }
                    Label {
                        text: updates.percent + "%"
                        color: "#c2b4ff"
                    }
                }
                ProgressBar {
                    id: meter
                    from: 0
                    to: 100
                    value: updates.percent
                    Layout.fillWidth: true
                    Accessible.name: qsTr("Update download progress")
                    background: Rectangle {
                        implicitHeight: 7
                        radius: 4
                        color: "#393241"
                    }
                    contentItem: Item {
                        Rectangle {
                            width: parent.width * meter.visualPosition
                            height: parent.height
                            radius: 4
                            color: "#c2b4ff"
                        }
                    }
                }
                Label {
                    Layout.fillWidth: true
                    wrapMode: Text.Wrap
                    color: "#c5bdce"
                    text: updates.stage === "verifying" ? qsTr("Checking the installer’s integrity and signature.") : updates.stage === "ready" ? (updates.installing ? qsTr("Windows may ask for administrator approval. Syphon will reopen after installation.") : updates.message || qsTr("Syphon will update when active transfers finish.")) : updates.stage === "cancelled" ? qsTr("You can retry from Check for updates.") : updates.stage === "failed" ? updates.message : qsTr("Downloading the installer. Syphon will verify it before installation.")
                }
            }
        }
        Label {
            visible: !updates.showProgress && text !== ""
            text: updates.message
            color: "#c5bdce"
            Layout.fillWidth: true
            wrapMode: Text.Wrap
        }
        Rectangle {
            visible: updates.showRelease || updates.showProgress
            Layout.fillWidth: true
            Layout.preferredHeight: 1
            color: "#20ffffff"
        }
        RowLayout {
            visible: updates.showRelease || updates.showProgress
            Layout.fillWidth: true
            UpdateButton {
                text: updates.showProgress ? qsTr("Close") : qsTr("Later")
                onClicked: {
                    if (!updates.downloading && !updates.installRequested)
                        updates.showProgress = false;
                    updates.close();
                }
            }
            UpdateButton {
                visible: updates.showRelease && !updates.showProgress
                text: qsTr("Skip this version")
                onClicked: {
                    preferences.skippedVersion = updates.release.tag;
                    updates.close();
                }
            }
            Item {
                Layout.fillWidth: true
            }
            UpdateButton {
                visible: !updates.showProgress || ["downloading", "ready"].includes(updates.stage)
                primary: true
                text: updates.showProgress ? updates.stage === "ready" ? (updates.installRequested ? qsTr("Cancel update") : qsTr("Install update")) : qsTr("Cancel download") : updates.release?.installer ? qsTr("Update now") : qsTr("Open release page")
                enabled: !updates.installing && (updates.stage !== "ready" || updates.canInstall || updates.installRequested)
                onClicked: {
                    if (!updates.showProgress) {
                        if (updates.release?.installer)
                            updates.startDownload();
                        else if (updates.release)
                            Qt.openUrlExternally(updates.release.url);
                    } else if (updates.stage === "ready") {
                        if (updates.installRequested) {
                            updates.installRequested = false;
                            updates.stage = "cancelled";
                        } else {
                            updates.installRequested = true;
                            updates.applyReadyUpdate();
                        }
                    } else {
                        updates.request("POST", "/updates/download/cancel", null, () => updates.readProgress());
                    }
                }
            }
        }
    }

    Timer {
        interval: 350
        repeat: true
        running: updates.installRequested && updates.showProgress && !updates.installing && ["downloading", "verifying"].includes(updates.stage)
        onTriggered: updates.readProgress()
    }

    function readProgress() {
        if (readingProgress)
            return;
        readingProgress = true;
        request("GET", "/updates/download", null, (ok, data) => {
            readingProgress = false;
            if (!ok)
                return;
            stage = data.stage;
            if (stage === "cancelled" || stage === "failed")
                installRequested = false;
            percent = data.percent;
            message = data.error || "";
            applyReadyUpdate();
        });
    }

    function startDownload() {
        showProgress = true;
        installRequested = true;
        stage = "downloading";
        percent = 0;
        request("POST", "/updates/download?tag=" + encodeURIComponent(release.tag), null, (ok, data) => {
            if (ok)
                readProgress();
            else {
                installRequested = false;
                stage = "failed";
                message = data.error || qsTr("Could not start the update download.");
            }
        });
    }

    Timer {
        interval: 5000
        running: updates.connected
        onTriggered: updates.check(true)
    }
    Timer {
        interval: 6 * 60 * 60 * 1000
        repeat: true
        running: updates.connected
        onTriggered: updates.check(true)
    }

    function showOffer() {
        if (!pendingOffer || !canPrompt || showProgress)
            return;
        pendingOffer = false;
        offeredTag = release.tag;
        showRelease = true;
        if (!visible)
            present();
    }

    function applyReadyUpdate() {
        if (stage !== "ready" || installing || !installRequested || !canInstall)
            return;
        installing = true;
        request("POST", "/updates/install", null, (ok, data) => {
            if (ok) {
                installCommitted();
                return;
            }
            installing = false;
            installRequested = false;
            message = data.error || qsTr("The update could not be started. Syphon is still open.");
            if (!visible)
                present();
        });
    }

    function check(automatic: bool) {
        if (checking || showProgress || installing)
            return;
        checking = true;
        message = "";
        request("GET", "/updates?skipped=" + encodeURIComponent(preferences.skippedVersion), null, (ok, data) => {
            checking = false;
            if (!ok) {
                message = data.error || qsTr("Could not check for updates.");
                return;
            }
            if (automatic && (!data.release?.installer || data.release.tag === offeredTag))
                return;
            release = data.release;
            if (release) {
                pendingOffer = true;
                showOffer();
            } else
                message = qsTr("No newer release found.");
        });
    }

    component UpdateButton: Button {
        id: action
        property bool primary: false
        implicitHeight: 32
        leftPadding: 9
        rightPadding: 9
        hoverEnabled: true
        contentItem: Label {
            text: action.text
            color: action.enabled ? "#eeeaf2" : "#8c8594"
            verticalAlignment: Text.AlignVCenter
        }
        background: Rectangle {
            radius: 8
            color: action.down ? "#27232e" : action.primary ? "#463b61" : "#302e36"
            border.color: action.visualFocus ? "#c2baff" : "#28ffffff"
        }
    }
}
