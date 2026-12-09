pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import QtQuick.Window
import QtCore
import Qt.labs.platform as Platform

ApplicationWindow {
    id: shell
    width: 800
    height: 540
    minimumWidth: 560
    minimumHeight: 400
    visible: !Qt.application.arguments.includes("--syphon-background") || !tray.available
    readonly property bool reducedMotion: Qt.application.arguments.includes("--reduce-motion")
    property bool shutdownRequested: false
    property bool closeAfterQueue: false
    property var queueTasks: new Set()
    property var activeTransferIds: new Set()
    property bool floatingOpenPending: false
    property alias page: sidebar.currentPage
    onClosing: event => {
        if (shutdownRequested)
            return;
        event.accepted = false;
        if (!tray.available || windowPreferences.closeAction === "quit")
            requestQuit();
        else if (windowPreferences.closeAction === "tray")
            hide();
        else
            windowChoice.present();
    }
    Settings {
        id: windowPreferences
        location: downloads.preferencesLocation
        category: "Arachne/Window"
        property string closeAction: ""
        property bool minimizeToTray: false
    }

    function minimizeWindow() {
        if (tray.available && windowPreferences.minimizeToTray)
            hide();
        else
            showMinimized();
    }

    function finishQuit() {
        if (shutdownRequested)
            return;
        shutdownRequested = true;
        // A confirmed quit must bypass close-to-tray policy and dialog close vetoes.
        Qt.callLater(() => Qt.exit(0));
    }

    function requestQuit() {
        if (downloads.tasks.some(shell.isQueueWork))
            quitChoice.present();
        else
            shell.finishQuit();
    }

    TransferDecision {
        id: windowChoice
        ownerWindow: shell
        title: qsTr("Close Syphon")
        message: qsTr("Keep Syphon in the system tray to continue downloads and receive browser requests, or quit the app.")
        rememberLabel: qsTr("Remember my choice")
        secondaryLabel: qsTr("Quit Syphon")
        primaryLabel: qsTr("Keep in tray")
        onDecided: (keep, remember) => {
            if (keep) {
                if (remember) windowPreferences.closeAction = "tray";
                shell.hide();
            } else if (downloads.tasks.some(shell.isQueueWork)) {
                quitChoice.rememberClose = remember;
                quitChoice.present();
            } else {
                if (remember) windowPreferences.closeAction = "quit";
                shell.finishQuit();
            }
        }
    }

    TransferDecision {
        id: quitChoice
        property bool rememberClose: false
        ownerWindow: shell
        title: qsTr("Quit Syphon?")
        message: qsTr("Active transfers will stop. Downloads that support resuming can continue when you reopen Syphon. Other downloads may need to start over.")
        primaryLabel: qsTr("Quit Syphon")
        onDecided: (quit, remember) => {
            if (quit) {
                if (rememberClose) windowPreferences.closeAction = "quit";
                shell.finishQuit();
            }
            rememberClose = false;
        }
        onClosed: rememberClose = false
    }

    function navigate(index: int) { page = index }
    function restoreWindow() {
        trayMenu.close()
        show()
        if (visibility === Window.Minimized) showNormal()
        raise()
        requestActivate()
    }
    function toggleMaximized() {
        if (visibility === Window.Maximized) showNormal()
        else showMaximized()
    }
    title: "Syphon"
    flags: Qt.Window | Qt.FramelessWindowHint
    color: "transparent"
    font.family: chivo.name

    QueueCompletionCountdown {
        id: queueCountdown
        transientParent: null
        onExpired: {
            if (!shell.closeAfterQueue || !downloads.connected || downloads.busy || updateWindows.downloading)
                return;
            downloads.request("GET", "/tasks", null, (ok, tasks) => {
                if (ok && shell.closeAfterQueue && !downloads.busy && !updateWindows.downloading
                    && !tasks.some(shell.isQueueWork))
                    shell.finishQuit();
            });
        }
    }

    onCloseAfterQueueChanged: {
        if (!closeAfterQueue) {
            queueTasks.clear();
            queueCountdown.cancel();
        }
    }

    function isQueueWork(task: var): bool {
        return ["Queued", "Starting", "Downloading", "RetryWaiting", "Pausing", "Assembling", "Publishing"].includes(task.state);
    }

    function observeQueue() {
        if (!closeAfterQueue)
            return;
        const active = downloads.tasks.filter(shell.isQueueWork);
        if (active.length) {
            queueCountdown.cancel();
            for (const task of active)
                queueTasks.add(task.id);
        } else if (queueTasks.size) {
            const completed = downloads.tasks.filter(task => queueTasks.has(task.id) && task.state === "Completed");
            if (completed.length === queueTasks.size && !updateWindows.downloading) {
                const left = shell.Screen.virtualX;
                const top = shell.Screen.virtualY;
                const right = left + Math.min(shell.Screen.width, shell.Screen.desktopAvailableWidth);
                const bottom = top + Math.min(shell.Screen.height, shell.Screen.desktopAvailableHeight);
                const centeredX = shell.x + Math.round((shell.width - queueCountdown.width) / 2);
                const centeredY = shell.y + Math.round((shell.height - queueCountdown.height) / 2);
                queueCountdown.x = Math.round(Math.max(left, Math.min(centeredX, right - queueCountdown.width)));
                queueCountdown.y = Math.round(Math.max(top, Math.min(centeredY, bottom - queueCountdown.height)));
                queueCountdown.start(30);
            }
            queueTasks.clear();
        }
    }

    Platform.SystemTrayIcon {
        id: tray
        visible: available
        icon.source: Qt.resolvedUrl("assets/syphon-app-32.png")
        tooltip: qsTr("Syphon · %1 active · %2 paused").arg(trayMenu.activeCount).arg(trayMenu.pausedCount)
        onActivated: reason => {
            if (reason === Platform.SystemTrayIcon.Context)
                trayMenu.showAt(geometry);
            else if (reason === Platform.SystemTrayIcon.Trigger || reason === Platform.SystemTrayIcon.DoubleClick)
                shell.restoreWindow();
        }
    }

    SyphonTrayMenu {
        id: trayMenu
        transientParent: null
        pausable: downloads.connected && !downloads.busy && downloads.tasks.some(task => ["Queued", "Starting", "Downloading", "RetryWaiting", "Assembling"].includes(task.state))
        resumable: downloads.connected && !downloads.busy && downloads.tasks.some(task => task.state === "Paused" && !task.restartRequired)
        activeCount: downloads.tasks.filter(shell.isQueueWork).length
        pausedCount: downloads.tasks.filter(task => task.state === "Paused").length
        onShowTransfersRequested: shell.showFloatingTransfers()
        onOpenRequested: { shell.page = 0; shell.restoreWindow() }
        onPauseRequested: changeTransfers(true)
        onResumeRequested: changeTransfers(false)
        onExitRequested: shell.requestQuit()

        function changeTransfers(pause: bool) {
            const tasks = downloads.tasks.filter(task => pause
                ? ["Queued", "Starting", "Downloading", "RetryWaiting", "Assembling"].includes(task.state)
                : task.state === "Paused" && !task.restartRequired);
            if (!downloads.connected || downloads.busy || !tasks.length)
                return;
            if (pause) {
                downloads.pauseTransfers(tasks);
                return;
            }
            downloads.busy = true;
            downloads.errorText = "";
            let remaining = tasks.length;
            for (const task of tasks) {
                downloads.request("POST", "/tasks/" + task.id + "/resume", null, (ok, data) => {
                    if (!ok)
                        downloads.errorText = data.error || qsTr("Syphon could not change a transfer.");
                    if (--remaining === 0) {
                        downloads.busy = false;
                        downloads.refresh();
                    }
                });
            }
        }
    }

    Shortcut {
        id: newDownloadShortcut
        sequence: StandardKey.New
        enabled: downloads.connected && !downloads.busy && !downloads.modalOpen
        onActivated: {
            shell.page = 0;
            downloads.openNewDownload();
        }
    }
    Shortcut {
        id: findDownloadShortcut
        sequence: StandardKey.Find
        enabled: !downloads.modalOpen
        onActivated: {
            shell.page = 0;
            search.forceActiveFocus();
            search.selectAll();
        }
    }
    FontLoader { id: headings; source: "assets/zalandosansexpanded.ttf" }
    FontLoader { id: chivo; source: "assets/chivo.ttf" }

    component FocusRing: Rectangle {
        color: "transparent"
        border.width: 2
        border.color: "#c2baff"
    }

    component PageTitle: Text {
        color: "#eeeaf2"
        font.family: headings.name
        font.pixelSize: 22
        font.weight: Font.DemiBold
        height: 27
        verticalAlignment: Text.AlignVCenter
    }

    component FooterButton: Button {
        id: action
        font: shell.font
        hoverEnabled: true
        height: 35
        width: Math.ceil(label.implicitWidth) + 26
        padding: 9
        leftPadding: 13
        rightPadding: 13
        property color ink: "#eeeaf2"
        property bool addIcon: false

        background: ArachneWovenWell {
            baseColor: action.hovered ? "#1c1c1e" : "#171719"
            FocusRing {
                anchors.fill: parent
                radius: parent.height / 2
                visible: action.visualFocus
            }
        }
        contentItem: Row {
            id: label
            spacing: 8
            Text {
                visible: action.addIcon
                text: "+"
                font: action.font
                color: action.ink
            }
            Text {
                text: action.text
                font: action.font
                color: action.ink
            }
        }
    }

    component SectionTitle: Text {
        color: "#c2baff"
        font.family: chivo.name
        font.pixelSize: 14
        font.weight: Font.DemiBold
        height: 17
        verticalAlignment: Text.AlignVCenter
    }

    component SettingRow: RowLayout {
        id: setting
        required property string label
        width: parent.width
        height: 38
        spacing: 8
        Label {
            Layout.fillWidth: true
            text: setting.label
            color: "#eeeaf2"
            font: shell.font
        }
    }

    component SettingField: TextField {
        id: settingField
        Layout.preferredWidth: 140
        Layout.preferredHeight: 31
        leftPadding: 11
        rightPadding: 11
        topPadding: 7
        bottomPadding: 7
        font: shell.font
        color: "#eeeaf2"
        selectByMouse: true
        background: ArachneWovenWell {
            FocusRing {
                anchors.fill: parent
                anchors.margins: -2
                radius: height / 2
                visible: settingField.activeFocus
            }
        }
    }

    FloatingTransfers {
        id: floatingTransfers
        commandsAvailable: downloads.connected && !downloads.busy
        onMainWindowRequested: { shell.page = 0; shell.restoreWindow() }
        onCancelRequested: id => downloads.command("/tasks/" + id + "/cancel", null, null)
        onPlaylistDetailsRequested: id => downloads.showPlaylistDetails(id)
        transientParent: null
        transfers: downloads.tasks.filter(shell.isQueueWork)
            .concat(downloads.tasks.filter(task => task.state === "Paused"))
        onTransferAction: (id, pause) => {
            const task = downloads.tasks.find(item => item.id === id);
            if (!task)
                return;
            if (pause)
                downloads.pauseTransfers([task]);
            else
                downloads.command("/tasks/" + id + (task.restartRequired ? "/restart" : "/resume"), null, null);
        }
    }

    function toggleFloatingTransfers() {
        if (floatingTransfersIsOnScreen() && floatingTransfers.visible) {
            floatingTransfers.close()
            return
        }
        showFloatingTransfers()
    }

    function floatingTransfersIsOnScreen(): bool {
        const left = shell.Screen.virtualX
        const top = shell.Screen.virtualY
        const right = left + Math.min(shell.Screen.width, shell.Screen.desktopAvailableWidth)
        const bottom = top + Math.min(shell.Screen.height, shell.Screen.desktopAvailableHeight)
        return floatingTransfers.x < right && floatingTransfers.x + floatingTransfers.width > left
            && floatingTransfers.y < bottom && floatingTransfers.y + floatingTransfers.height > top
    }

    function observeFloatingTransfers() {
        const active = downloads.tasks.filter(shell.isQueueWork)
        const started = active.some(task => !activeTransferIds.has(task.id))
        activeTransferIds = new Set(active.map(task => task.id))
        floatingOpenPending = active.length > 0 && (floatingOpenPending || started)
        showPendingFloatingTransfers()
    }

    function showPendingFloatingTransfers() {
        if (!floatingOpenPending || downloads.modalOpen)
            return
        floatingOpenPending = false
        if (!floatingTransfers.visible || !floatingTransfersIsOnScreen())
            showFloatingTransfers()
    }

    function showFloatingTransfers() {
        if (!floatingTransfers.positioned || !floatingTransfersIsOnScreen()) {
            const left = shell.Screen.virtualX
            const top = shell.Screen.virtualY
            const right = left + Math.min(shell.Screen.width, shell.Screen.desktopAvailableWidth)
            const bottom = top + Math.min(shell.Screen.height, shell.Screen.desktopAvailableHeight)
            const centeredX = shell.x + (shell.width - floatingTransfers.width) / 2
            const centeredY = shell.y + (shell.height - floatingTransfers.height) / 2
            floatingTransfers.x = Math.max(left, Math.min(centeredX, right - floatingTransfers.width))
            floatingTransfers.y = Math.max(top, Math.min(centeredY, bottom - floatingTransfers.height))
            floatingTransfers.positioned = true
        }
        floatingTransfers.show()
        floatingTransfers.raise()
        floatingTransfers.requestActivate()
    }

    Shortcut {
        objectName: "showFloatingTransfers"
        sequence: "Ctrl+Shift+T"
        context: Qt.ApplicationShortcut
        onActivated: shell.toggleFloatingTransfers()
    }

    ArachneSurface {
        id: surface
        objectName: "weaveSurface"
        anchors.fill: parent
        radius: 24
        border.color: "#625f6a"

        Rectangle {
            x: 18
            y: 58
            width: parent.width - 36
            height: 1
            color: "#18ffffff"
        }

        Item {
            id: titleBar
            objectName: "weaveTitleBar"
            x: 18
            y: 12
            width: parent.width - 36
            height: 35
            Image {
                source: "assets/syphon-app-32.png"
                mipmap: true
                width: 26
                height: 24
                anchors.verticalCenter: parent.verticalCenter
                fillMode: Image.PreserveAspectFit
            }
            Text {
                x: 35
                anchors.verticalCenter: parent.verticalCenter
                text: "Syphon"
                font: shell.font
                color: "#eeeaf2"
            }
            TapHandler { onDoubleTapped: shell.toggleMaximized() }
            DragHandler {
                target: null
                onActiveChanged: if (active) shell.startSystemMove()
            }

            ArachneWovenWell {
                objectName: "weaveWindowControls"
                anchors.right: parent.right
                width: 108
                height: 35
                Row {
                    anchors.centerIn: parent
                    Repeater {
                        model: [
                            { name: "Minimize", icon: "minimize.svg" },
                            { name: shell.visibility === Window.Maximized ? "Restore" : "Maximize",
                                icon: shell.visibility === Window.Maximized ? "restore.svg" : "maximize.svg" },
                            { name: "Close", icon: "close.svg" }
                        ]
                        delegate: WeaveButton {
                            id: windowAction
                            required property int index
                            required property var modelData
                            text: modelData.name
                            iconSource: "assets/" + modelData.icon
                            width: 34
                            height: 29
                            background: Rectangle {
                                radius: height / 2
                                color: windowAction.hovered ? "#12ffffff" : "transparent"
                                FocusRing {
                                    anchors.fill: parent
                                    radius: parent.radius
                                    visible: windowAction.visualFocus
                                }
                            }
                            onClicked: {
                                switch (index) {
                                case 0: shell.minimizeWindow(); break
                                case 1: shell.toggleMaximized(); break
                                case 2: shell.close(); break
                                }
                            }
                        }
                    }
                }
            }
        }

        ArachneWovenWell {
            id: sidebar
            objectName: "weaveSidebar"
            x: 18
            y: (surface.height - height) / 2 + 26
            width: 58
            height: 158
            radius: 19
            lowerHighlight: true
            property int currentPage: 0
            property string filter: "All downloads"

            Column {
                anchors.centerIn: parent
                spacing: 10
                Repeater {
                    model: ["Home", "Settings", "Help"]
                    WeaveButton {
                        id: navButton
                        required property int index
                        required property string modelData
                        readonly property string iconName: ["home", "settings", "help"][index]
                        objectName: "weaveNav" + modelData
                        width: 40
                        height: 40
                        cornerRadius: 20
                        text: modelData
                        iconSource: "assets/" + (selected ? "weave-" + iconName + "-selected" : iconName) + ".svg"
                        selected: index === sidebar.currentPage
                        Accessible.checkable: true
                        Accessible.checked: selected
                        onClicked: shell.navigate(index)
                        background: Item {
                            Rectangle {
                                y: 2
                                width: parent.width
                                height: parent.height
                                radius: 20
                                color: "#55000000"
                                visible: !navButton.selected
                            }
                            Rectangle {
                                anchors.fill: parent
                                radius: 20
                                color: navButton.selected ? "#8f85f0" : "#39363f"
                                gradient: navButton.selected || navButton.hovered ? null : matte
                                Gradient {
                                    id: matte
                                    GradientStop { position: 0; color: "#2d2d30" }
                                    GradientStop { position: 1; color: "#212124" }
                                }
                                FocusRing {
                                    anchors.fill: parent
                                    radius: 20
                                    visible: navButton.visualFocus
                                }
                            }
                        }
                    }
                }
            }
        }

        Item {
            id: pageArea
            x: 96
            width: parent.width - x - 18
            height: parent.height

            Item {
                id: downloadsPage
                objectName: "weaveDownloadsPage"
                anchors.fill: parent
                visible: sidebar.currentPage === 0
                readonly property bool wrapTools: width < downloadsTitle.implicitWidth + searchAndFilter.naturalWidth + 12

                PageTitle {
                    id: downloadsTitle
                    y: downloadsPage.wrapTools ? 75 : 82
                    text: "Downloads"
                }

                ArachneWovenWell {
                    id: searchAndFilter
                    objectName: "weaveSearchFilter"
                    readonly property real inset: 4
                    readonly property real naturalWidth: 2 * inset + 211 + filterButton.width
                    x: downloadsPage.wrapTools ? 0 : parent.width - width
                    y: downloadsPage.wrapTools ? 114 : 75
                    width: Math.min(parent.width, naturalWidth)
                    height: 41
                    radius: 12
                    lowerHighlight: true

                    TextField {
                        id: search
                        objectName: "downloadSearch"
                        x: searchAndFilter.inset
                        y: searchAndFilter.inset
                        width: parent.width - filterButton.width - 2 * searchAndFilter.inset
                        height: parent.height - 2 * searchAndFilter.inset
                        font: shell.font
                        leftPadding: 38
                        rightPadding: clearSearch.visible ? 31 : 12
                        placeholderText: "Search downloads"
                        placeholderTextColor: "#b6afbf"
                        color: "#eeeaf2"
                        selectByMouse: true
                        Accessible.name: placeholderText
                        background: Item {}
                        Image {
                            x: 10
                            anchors.verticalCenter: parent.verticalCenter
                            width: 16
                            height: 16
                            source: "assets/search.svg"
                        }
                        FocusRing {
                            anchors.left: parent.left
                            anchors.right: parent.right
                            anchors.leftMargin: 26
                            height: parent.height
                            radius: 16
                            visible: search.activeFocus
                        }
                        WeaveButton {
                            id: clearSearch
                            objectName: "clearDownloadSearch"
                            visible: search.text.length > 0
                            anchors.right: parent.right
                            anchors.verticalCenter: parent.verticalCenter
                            text: qsTr("Clear search")
                            iconSource: "assets/close.svg"
                            flush: true
                            width: 29
                            height: 29
                            onClicked: {
                                search.clear()
                                search.forceActiveFocus()
                            }
                        }
                    }

                    WeaveDropdown {
                        id: filterButton
                        objectName: "weaveFilterButton"
                        Accessible.name: qsTr("Filter downloads")
                        anchors.right: parent.right
                        anchors.rightMargin: searchAndFilter.inset
                        y: searchAndFilter.inset
                        width: 143
                        height: parent.height - 2 * searchAndFilter.inset
                        font: shell.font
                        model: ["All downloads", "Active", "Paused", "Completed", "Failed", "Cancelled"]
                        onActivated: index => downloads.filter = textAt(index)
                        Connections {
                            target: downloads
                            function onFilterChanged() {
                                filterButton.currentIndex = Math.max(0, filterButton.find(downloads.filter))
                            }
                        }
                        popup.objectName: "downloadFilterMenu"
                    }

                }

                DownloadsPanel {
                    id: downloads
                    objectName: "downloadsPanel"
                    floatingTransfersVisible: floatingTransfers.visible && shell.floatingTransfersIsOnScreen()
                    onFloatingTransfersRequested: shell.toggleFloatingTransfers()
                    onTasksChanged: {
                        shell.observeQueue()
                        shell.observeFloatingTransfers()
                    }
                    onModalOpenChanged: shell.showPendingFloatingTransfers()
                    onConnectedChanged: {
                        if (!connected) {
                            shell.queueTasks.clear();
                            queueCountdown.cancel();
                        }
                    }
                    y: downloadsPage.wrapTools ? 175 : 125
                    width: parent.width
                    height: parent.height - y - 18
                    query: search.text
                    onWindowRestoreRequested: shell.restoreWindow()
                    onSetupShutdownRequested: shell.finishQuit()
                    onResetFiltersRequested: {
                        search.clear()
                        downloads.filter = "All downloads"
                        search.forceActiveFocus()
                    }
                }
            }
            PageTitle {
                y: 82
                visible: shell.page !== 0
                text: shell.page === 1 ? "Settings" : "Help"
            }
            ScrollView {
                id: settingsView
                objectName: "settingsView"
                visible: shell.page === 1
                anchors.fill: parent
                anchors.topMargin: 118
                anchors.bottomMargin: 18
                clip: true
                rightPadding: 16
                contentWidth: availableWidth
                ScrollBar.horizontal.policy: ScrollBar.AlwaysOff
                ScrollBar.vertical: WeaveScrollBar {
                    id: settingsScrollBar
                    parent: settingsView
                    anchors.top: settingsView.top
                    anchors.right: settingsView.right
                    anchors.bottom: settingsView.bottom
                    visible: settingsView.visible && size < 1
                }

                function revealFocusedControl(control: Item) {
                    if (!control.activeFocus)
                        return;
                    const view = contentItem as Flickable;
                    const top = control.mapToItem(view.contentItem, 0, 0).y;
                    if (top < view.contentY)
                        view.contentY = top;
                    else if (top + control.height > view.contentY + view.height)
                        view.contentY = top + control.height - view.height;
                }

                ColumnLayout {
                    width: settingsView.availableWidth
                    spacing: 8
                    MattePanel {
                        contentItem: ColumnLayout {
                            Label { text: qsTr("System tray"); color: "#c2baff"; font.bold: true }
                            WeaveToggle {
                                text: qsTr("Minimize to the system tray")
                                checked: windowPreferences.minimizeToTray
                                enabled: tray.available
                                onToggled: windowPreferences.minimizeToTray = checked
                                onActiveFocusChanged: settingsView.revealFocusedControl(this)
                            }
                            WeaveButton {
                                text: qsTr("Reset remembered close choice")
                                enabled: windowPreferences.closeAction !== ""
                                onClicked: windowPreferences.closeAction = ""
                                onActiveFocusChanged: settingsView.revealFocusedControl(this)
                            }
                            Label { text: qsTr("Downloads"); color: "#c2baff"; font.bold: true }
                            WeaveToggle {
                                objectName: "defaultSingleConnection"
                                onActiveFocusChanged: settingsView.revealFocusedControl(this)
                                text: qsTr("Use a single connection by default")
                                checked: downloads.preferSingleConnection
                                palette.windowText: "#eeeaf2"
                                onToggled: downloads.preferSingleConnection = checked
                            }
                            WeaveToggle {
                                onActiveFocusChanged: settingsView.revealFocusedControl(this)
                                text: qsTr("Show a dialog when a download completes")
                                checked: downloads.showCompletionDialogs
                                palette.windowText: "#eeeaf2"
                                onToggled: downloads.showCompletionDialogs = checked
                            }
                            Label { text: qsTr("Save folder"); color: "#eeeaf2" }
                            Label {
                                objectName: "settingsSaveFolder"
                                text: downloads.savedDownloadFolder || downloads.defaultDownloadFolder
                                color: "#b6afbf"
                                Layout.fillWidth: true
                                elide: Text.ElideMiddle
                            }
                            GridLayout {
                                id: folderActions
                                Layout.fillWidth: true
                                columns: settingsView.availableWidth - 24 >= chooseFolder.implicitWidth + resetFolder.implicitWidth + columnSpacing ? 2 : 1
                                WeaveButton {
                                    id: chooseFolder
                                    objectName: "chooseSaveFolder"
                                    onActiveFocusChanged: settingsView.revealFocusedControl(this)
                                    text: qsTr("Choose folder…")
                                    matte: true
                                    onClicked: downloads.chooseDownloadFolder(downloads.savedDownloadFolder || downloads.defaultDownloadFolder, true)
                                }
                                WeaveButton {
                                    id: resetFolder
                                    objectName: "resetSaveFolder"
                                    onActiveFocusChanged: settingsView.revealFocusedControl(this)
                                    text: qsTr("Use system Downloads folder")
                                    matte: true
                                    enabled: downloads.savedDownloadFolder !== ""
                                    onClicked: downloads.savedDownloadFolder = ""
                                }
                            }
                        }
                    }
                    MattePanel {
                        contentItem: ColumnLayout {
                            Label { text: "Duplicate downloads"; color: "#c2baff"; font.bold: true }
                            GridLayout {
                                id: duplicateActionRow
                                Layout.fillWidth: true
                                columns: width >= 420 ? 2 : 1
                                columnSpacing: 12
                                Label {
                                    text: qsTr("Default action")
                                    color: "#eeeaf2"
                                    Layout.fillWidth: duplicateActionRow.columns === 2
                                }
                                WeaveDropdown {
                                    id: duplicateDefault
                                    objectName: "duplicateDefault"
                                    focusPolicy: Qt.StrongFocus
                                    onActiveFocusChanged: settingsView.revealFocusedControl(this)
                                    Accessible.name: qsTr("Default duplicate download action")
                                    Layout.fillWidth: duplicateActionRow.columns === 1
                                    Layout.preferredWidth: 285
                                    textRole: "label"
                                    valueRole: "choice"
                                    model: [
                                        {choice: "", label: qsTr("Ask every time")},
                                        {choice: "existing", label: qsTr("Use the existing download")},
                                        {choice: "numbered", label: qsTr("Save a numbered copy")},
                                        {choice: "replace", label: qsTr("Replace after the new download succeeds")}
                                    ]
                                    currentIndex: Math.max(0, indexOfValue(downloads.duplicatePreference))
                                    onActivated: index => downloads.duplicatePreference = valueAt(index)
                                }
                            }
                        }
                    }
                    MattePanel {
                        contentItem: ColumnLayout {
                            Label { text: qsTr("Browser integration"); color: "#c2baff"; font.bold: true }
                            WeaveButton {
                                text: qsTr("Connect your browser")
                                matte: true
                                onActiveFocusChanged: settingsView.revealFocusedControl(this)
                                onClicked: browserConnection.present()
                            }
                        }
                    }
                    MattePanel {
                        contentItem: ColumnLayout {
                            Label { text: qsTr("Updates"); color: "#c2baff"; font.bold: true }
                            WeaveButton {
                                text: qsTr("Check for updates")
                                matte: true
                                onActiveFocusChanged: settingsView.revealFocusedControl(this)
                                onClicked: updateWindows.present()
                            }
                        }
                    }
                    MattePanel {
                        contentItem: ColumnLayout {
                            Label { text: qsTr("Queue completion"); color: "#c2baff"; font.bold: true }
                            WeaveToggle {
                                text: qsTr("Close Syphon after the queue finishes")
                                checked: shell.closeAfterQueue
                                onToggled: shell.closeAfterQueue = checked
                                onActiveFocusChanged: settingsView.revealFocusedControl(this)
                            }
                        }
                    }
                }
            }

            ScrollView {
                id: helpView
                objectName: "helpView"
                visible: shell.page === 2
                anchors.fill: parent
                anchors.topMargin: 118
                anchors.bottomMargin: 18
                clip: true
                rightPadding: helpScrollBar.visible ? 16 : 0
                contentWidth: availableWidth
                ScrollBar.horizontal.policy: ScrollBar.AlwaysOff
                ScrollBar.vertical: WeaveScrollBar {
                    id: helpScrollBar
                    parent: helpView
                    anchors.top: helpView.top
                    anchors.right: helpView.right
                    anchors.bottom: helpView.bottom
                    visible: helpView.visible && size < 1
                }

                ColumnLayout {
                    width: helpView.availableWidth
                    spacing: 8

                    HelpTopic {
                        heading: qsTr("Start a download")
                        description: qsTr("Use Add download to enter a file link.")
                    }
                    HelpTopic {
                        heading: qsTr("Find a download")
                        description: qsTr("Search by filename or use the status dropdown to narrow the list.")
                    }
                    HelpPanel {
                        contentItem: ColumnLayout {
                            spacing: 6
                            HelpPanelTitle {
                                text: qsTr("Keyboard shortcuts")
                                Layout.bottomMargin: 2
                            }
                            HelpShortcut {
                                description: qsTr("New download")
                                keys: newDownloadShortcut.nativeText
                            }
                            HelpShortcut {
                                description: qsTr("Find downloads")
                                keys: findDownloadShortcut.nativeText
                            }
                        }
                    }
                }
            }
        }
    }
    BrowserConnectionDialog {
        id: browserConnection
        ownerWindow: shell
        request: downloads.endpoint ? (done) => downloads.request("GET", "/browser/extension-folder", null, done) : null
    }

    UpdateWindows {
        id: updateWindows
        ownerWindow: shell
        preferencesLocation: downloads.preferencesLocation
        connected: downloads.connected && !!downloads.endpoint
        canPrompt: !downloads.modalOpen && !windowChoice.visible && !quitChoice.visible
        canInstall: !downloads.busy && !downloads.modalOpen && !downloads.tasks.some(shell.isQueueWork)
        onInstallCommitted: shell.finishQuit()
        request: (method, path, body, done) => downloads.request(method, path, body, done)
    }

    component MattePanel: Pane {
        Layout.fillWidth: true
        padding: 12
        background: Rectangle {
            radius: 13
            color: "#1d1c20"
        }
    }

    component HelpPanel: MattePanel {
        topPadding: 10
        bottomPadding: 10
        background: Rectangle {
            radius: 10
            color: "#1d1c20"
            border.color: "#12ffffff"
        }
    }

    component HelpPanelTitle: Label {
        color: "#c2baff"
        font.pixelSize: 13
        font.weight: Font.DemiBold
        Accessible.role: Accessible.Heading
    }

    component HelpTopic: HelpPanel {
        id: topic
        required property string heading
        required property string description
        contentItem: ColumnLayout {
            spacing: 5
            HelpPanelTitle { text: topic.heading }
            Label {
                text: topic.description
                color: "#c4bdce"
                font.pixelSize: 12
                lineHeight: 1.5
                Layout.fillWidth: true
                wrapMode: Text.Wrap
            }
        }
    }

    component HelpShortcut: RowLayout {
        id: shortcut
        required property string description
        required property string keys
        Layout.fillWidth: true
        spacing: 6
        Accessible.role: Accessible.StaticText
        Accessible.name: description + ", " + keys

        Label {
            Layout.fillWidth: true
            text: shortcut.description
            color: "#c4bdce"
            font.pixelSize: 12
            wrapMode: Text.Wrap
            Accessible.ignored: true
        }
        Row {
            spacing: 3
            Accessible.ignored: true
            Repeater {
                model: shortcut.keys.split("+")
                delegate: Row {
                    id: keyPart
                    required property int index
                    required property string modelData
                    spacing: 3
                    Accessible.ignored: true
                    Label {
                        visible: keyPart.index > 0
                        anchors.verticalCenter: parent.verticalCenter
                        text: "+"
                        color: "#c4bdce"
                        font.pixelSize: 11
                        Accessible.ignored: true
                    }
                    Label {
                        padding: 5
                        topPadding: 2
                        bottomPadding: 2
                        text: keyPart.modelData
                        color: "#eeeaf2"
                        font.pixelSize: 11
                        Accessible.ignored: true
                        background: Rectangle {
                            radius: 4
                            color: "#302c38"
                            border.color: "#1bffffff"
                        }
                    }
                }
            }
        }
    }

    component WeaveToggle: Switch {
        id: toggle
        Layout.fillWidth: true
        implicitHeight: Math.max(38, contentItem.implicitHeight + 8)
        contentItem: Text {
            text: toggle.text
            font: toggle.font
            color: "#eeeaf2"
            rightPadding: 48
            wrapMode: Text.Wrap
            verticalAlignment: Text.AlignVCenter
        }
        indicator: WeaveWell {
            x: toggle.width - width
            y: (toggle.height - height) / 2
            width: 38
            height: 22
            radius: 11
            border.color: toggle.visualFocus ? "#c2baff" : "#353438"
            Rectangle {
                x: toggle.checked ? 19 : 3
                y: 3
                width: 16
                height: 16
                radius: 8
                color: toggle.checked ? "#8f85f0" : "#706a79"
            }
        }
    }

    Repeater {
        model: [
            {
                edges: Qt.LeftEdge,
                x: 0,
                y: 8,
                width: 6,
                height: shell.height - 16,
                cursor: Qt.SizeHorCursor
            },
            {
                edges: Qt.RightEdge,
                x: shell.width - 6,
                y: 8,
                width: 6,
                height: shell.height - 16,
                cursor: Qt.SizeHorCursor
            },
            {
                edges: Qt.TopEdge,
                x: 8,
                y: 0,
                width: shell.width - 16,
                height: 6,
                cursor: Qt.SizeVerCursor
            },
            {
                edges: Qt.BottomEdge,
                x: 8,
                y: shell.height - 6,
                width: shell.width - 16,
                height: 6,
                cursor: Qt.SizeVerCursor
            },
            {
                edges: Qt.TopEdge | Qt.LeftEdge,
                x: 0,
                y: 0,
                width: 8,
                height: 8,
                cursor: Qt.SizeFDiagCursor
            },
            {
                edges: Qt.TopEdge | Qt.RightEdge,
                x: shell.width - 8,
                y: 0,
                width: 8,
                height: 8,
                cursor: Qt.SizeBDiagCursor
            },
            {
                edges: Qt.BottomEdge | Qt.LeftEdge,
                x: 0,
                y: shell.height - 8,
                width: 8,
                height: 8,
                cursor: Qt.SizeBDiagCursor
            },
            {
                edges: Qt.BottomEdge | Qt.RightEdge,
                x: shell.width - 8,
                y: shell.height - 8,
                width: 8,
                height: 8,
                cursor: Qt.SizeFDiagCursor
            }
        ]
        MouseArea {
            required property var modelData
            x: modelData.x
            y: modelData.y
            width: modelData.width
            height: modelData.height
            enabled: shell.visibility === Window.Windowed
            cursorShape: modelData.cursor
            onPressed: shell.startSystemResize(modelData.edges)
        }
    }
}

