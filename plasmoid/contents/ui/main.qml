/*
 * SPDX-FileCopyrightText: 2026 JheanLL <jheanlozano01@gmail.com>
 * SPDX-License-Identifier: MIT
 */

import QtQuick
import QtQuick.Window
import QtQuick.Layouts
import QtQuick.Controls as QQC2
import org.kde.plasma.plasmoid
import org.kde.plasma.core as PlasmaCore
import org.kde.plasma.components as PlasmaComponents
import org.kde.kirigami as Kirigami

PlasmoidItem {
    id: root

    readonly property string apiBase: "http://127.0.0.1:17429"
    readonly property string wsUrl: "ws://127.0.0.1:17429/ws"

    // Persisted appearance & view preferences
    readonly property string themeMode: Plasmoid.configuration.themeMode || "oled"
    readonly property string newsLayout: Plasmoid.configuration.newsLayout || "mosaic"
    readonly property string newsSort: Plasmoid.configuration.newsSort || "relevance"
    readonly property string lang: Plasmoid.configuration.language || "es"
    readonly property bool isLightTheme: themeMode === "light"

    function proxyThumb(url) {
        if (!url || url.length === 0) return ""
        return root.apiBase + "/img?url=" + encodeURIComponent(url)
    }

    function tr(esText, enText) {
        return root.lang === "en" ? enText : esText
    }

    // Minimalist reactive palette (green/red reserved strictly for prices & charts)
    readonly property color colCanvas: {
        if (themeMode === "light") return "#F4F4F6"
        if (themeMode === "graphite") return "#141519"
        if (themeMode === "system") return Kirigami.Theme.backgroundColor
        return "#09090B"
    }
    readonly property color colSurface: {
        if (themeMode === "light") return "#FFFFFF"
        if (themeMode === "graphite") return "#1C1E24"
        if (themeMode === "system") return Kirigami.Theme.alternateBackgroundColor
        return "#111114"
    }
    readonly property color colSurfaceAlt: {
        if (themeMode === "light") return "#ECECEF"
        if (themeMode === "graphite") return "#242730"
        if (themeMode === "system") return Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g, Kirigami.Theme.textColor.b, 0.06)
        return "#17171C"
    }
    readonly property color colHover: {
        if (themeMode === "light") return "#E8E8EC"
        if (themeMode === "graphite") return "#292D38"
        if (themeMode === "system") return Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g, Kirigami.Theme.textColor.b, 0.10)
        return "#1E1E25"
    }
    readonly property color colHairline: {
        if (themeMode === "light") return "#E2E2E7"
        if (themeMode === "graphite") return "#2C303C"
        if (themeMode === "system") return Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g, Kirigami.Theme.textColor.b, 0.14)
        return "#23232B"
    }
    readonly property color colTextPrimary: {
        if (themeMode === "light") return "#111114"
        if (themeMode === "system") return Kirigami.Theme.textColor
        return "#F4F4F5"
    }
    readonly property color colTextSecondary: {
        if (themeMode === "light") return "#52525B"
        if (themeMode === "system") return Kirigami.Theme.disabledTextColor
        return "#A1A1AA"
    }
    readonly property color colTextMuted: {
        if (themeMode === "light") return "#71717A"
        if (themeMode === "system") return Kirigami.Theme.disabledTextColor
        return "#71717A"
    }
    readonly property color colPillActive: isLightTheme ? "#18181B" : "#F4F4F5"
    readonly property color colPillActiveText: isLightTheme ? "#FFFFFF" : "#09090B"
    readonly property color colBull: isLightTheme ? "#16A34A" : "#22C55E"
    readonly property color colBear: isLightTheme ? "#DC2626" : "#EF4444"

    readonly property int adaptivePopupWidth: Math.min(840, Math.max(680, Math.round((Screen.width > 0 ? Screen.width : 1920) * 0.45)))

    property bool daemonOnline: false
    property bool wsConnected: false
    property var wsClient: null
    property var tickFlashMap: ({})
    property bool autoStartAttempted: false
    property double lastAutoStartMs: 0
    property var execDataSource: null
    property string primarySymbol: ""
    property string marketSession: "CLOSED"
    property string providerMode: "yahoo-free"
    property string lastError: ""
    property var primaryQuote: null
    property var quotesMap: ({})
    property var symbolsList: []
    property var pinnedSymbols: []
    property var targetAlerts: []
    property var activeAlerts: []
    property var activeAlertsBySymbol: ({})
    property var topAlert: null
    property var unreadNewsMap: ({})
    property var tickerNewsMap: ({})
    property var importantNewsMap: ({})
    property var generalNewsList: []

    property bool soundEnabled: true
    property string alarmSound: "pulse"
    property double alarmVolume: 0.7
    property int alarmAutoPauseSec: 3
    property bool newsAlertsEnabled: true
    property bool spikeEnabled: false
    property double spikeWindowPct: 2.5

    // Chart timeframe state ("1D", "1W", "1M", "1Y", "5Y") + client-side cache (zero flicker)
    property string chartRange: "1D"
    property var historyChartData: null
    property var chartCache: ({})
    property bool chartLoading: false

    // Stable news model (only updates when article IDs/order actually change -> zero Masonry flicker)
    property var stableNewsList: []
    property string lastNewsSig: ""

    // UI state: 0 = Featured, 1 = Ticker, 2 = Market
    property int newsScopeTab: 0
    property string formDirection: "below"
    property string statusFeedback: ""
    property bool volumeExpanded: false
    property bool viewMenuOpen: false
    property bool langMenuOpen: false
    property var searchResults: []
    property bool showSearchDropdown: false

    readonly property bool hasTicker: Boolean(primarySymbol && primarySymbol.length > 0)
    readonly property bool hasRingingAlarm: Boolean(activeAlerts && activeAlerts.length > 0)
    readonly property int primaryUnreadNews: Number(unreadNewsMap[primarySymbol] || 0)

    // Active chart series (keeps previous chart smoothly while loading new range -> zero flash)
    readonly property var activeChartPoints: {
        if (chartRange === "1D") {
            return primaryQuote ? (primaryQuote.sparkline || []) : []
        }
        if (historyChartData && historyChartData.points && historyChartData.points.length >= 2) {
            return historyChartData.points
        }
        return primaryQuote ? (primaryQuote.sparkline || []) : []
    }
    readonly property double activeChartRef: {
        if (chartRange !== "1D" && historyChartData) {
            return Number(historyChartData.reference_price || 0)
        }
        return primaryQuote ? Number(primaryQuote.previous_close || 0) : 0
    }
    readonly property double activeChartLow: {
        if (chartRange !== "1D" && historyChartData) {
            return Number(historyChartData.low || 0)
        }
        return (primaryQuote && primaryQuote.day_low !== null) ? Number(primaryQuote.day_low) : 0
    }
    readonly property double activeChartHigh: {
        if (chartRange !== "1D" && historyChartData) {
            return Number(historyChartData.high || 0)
        }
        return (primaryQuote && primaryQuote.day_high !== null) ? Number(primaryQuote.day_high) : 0
    }
    readonly property double activeChartChange: {
        if (chartRange !== "1D" && historyChartData) {
            return Number(historyChartData.change || 0)
        }
        return primaryQuote ? Number(primaryQuote.change || 0) : 0
    }
    readonly property double activeChartChangePct: {
        if (chartRange !== "1D" && historyChartData) {
            return Number(historyChartData.change_pct || 0)
        }
        return primaryQuote ? Number(primaryQuote.change_pct || 0) : 0
    }

    function syncStableNews() {
        var raw = []
        if (!root.hasTicker || newsScopeTab === 2) {
            raw = generalNewsList || []
        } else if (newsScopeTab === 0) {
            var imp = importantNewsMap[primarySymbol] || []
            raw = imp.length > 0 ? imp : (tickerNewsMap[primarySymbol] || [])
        } else {
            raw = tickerNewsMap[primarySymbol] || []
        }

        var copy = raw.slice(0)
        if (root.newsSort === "recent") {
            copy.sort(function(a, b) {
                return Number(b.published_ts || 0) - Number(a.published_ts || 0)
            })
        } else if (root.newsSort === "sources") {
            copy.sort(function(a, b) {
                var tierDiff = Number(a.source_tier || 2) - Number(b.source_tier || 2)
                if (tierDiff !== 0) return tierDiff
                var corrDiff = Number(b.corroborated_by || 1) - Number(a.corroborated_by || 1)
                if (corrDiff !== 0) return corrDiff
                return Number(b.published_ts || 0) - Number(a.published_ts || 0)
            })
        } else {
            copy.sort(function(a, b) {
                var sDiff = Number(b.score || 0) - Number(a.score || 0)
                if (sDiff !== 0) return sDiff
                return Number(b.published_ts || 0) - Number(a.published_ts || 0)
            })
        }

        var ids = []
        for (var i = 0; i < copy.length; i++) {
            ids.push(copy[i].id || copy[i].title)
        }
        var sig = root.primarySymbol + "|" + root.newsScopeTab + "|" + root.newsSort + "|" + ids.join(",")
        if (sig !== root.lastNewsSig) {
            root.lastNewsSig = sig
            root.stableNewsList = copy
        }
    }

    onNewsScopeTabChanged: syncStableNews()
    onNewsSortChanged: syncStableNews()

    // True shortest-column Masonry partitioning for N columns
    function buildMasonryColumns(items, colCount) {
        var cols = []
        var heights = []
        var n = Math.max(1, colCount)
        for (var c = 0; c < n; c++) {
            cols.push([])
            heights.push(0)
        }
        for (var i = 0; i < items.length; i++) {
            var it = items[i]
            var bestIdx = 0
            for (var j = 1; j < n; j++) {
                if (heights[j] < heights[bestIdx]) bestIdx = j
            }
            cols[bestIdx].push(it)
            var est = 72
            if (it.thumbnail_url && it.thumbnail_url.length > 0) est += 96
            if (it.summary && it.summary.length > 0) est += 34
            heights[bestIdx] += est
        }
        return cols
    }

    readonly property var filteredTargetAlerts: {
        var out = []
        for (var i = 0; i < targetAlerts.length; i++) {
            if (targetAlerts[i].symbol === primarySymbol) {
                out.push(targetAlerts[i])
            }
        }
        return out
    }

    preferredRepresentation: compactRepresentation
    switchWidth: Kirigami.Units.gridUnit * 16
    switchHeight: Kirigami.Units.gridUnit * 16

    toolTipMainText: {
        if (!daemonOnline) return "Plasma Stock Pulse (" + tr("desconectado", "offline") + ")"
        var parts = []
        for (var i = 0; i < pinnedSymbols.length; i++) {
            var sym = pinnedSymbols[i]
            var q = quotesMap[sym]
            if (q) {
                var s = q.change_pct >= 0 ? "+" : ""
                parts.push(sym + " $" + Number(q.price).toFixed(2) + " (" + s + Number(q.change_pct).toFixed(2) + "%)")
            } else {
                parts.push(sym)
            }
        }
        return parts.join("   ·   ")
    }

    toolTipSubText: {
        if (!daemonOnline) return "systemctl --user start plasma-stock-pulse"
        if (hasRingingAlarm && topAlert) return topAlert.title + "\n" + topAlert.message
        return sessionLabel(marketSession)
    }

    function sessionLabel(sess) {
        if (sess === "PRE") return "Pre-Market"
        if (sess === "REGULAR") return tr("Abierto", "Open")
        if (sess === "POST") return "After-Hours"
        return tr("Cerrado", "Closed")
    }

    function sessionShort(sess) {
        if (sess === "PRE") return "PRE"
        if (sess === "POST") return "POST"
        if (sess === "CLOSED") return "OFF"
        return ""
    }

    function isPinned(sym) {
        return pinnedSymbols.indexOf(sym) !== -1
    }

    function alertBgColor(kind) {
        if (kind === "target_above" || kind === "spike_up") return "#15803D"
        return "#B91C1C"
    }

    function alertGlowColor(kind) {
        if (kind === "target_above" || kind === "spike_up") return "#22C55E"
        return "#EF4444"
    }

    function relativeAge(tsSec) {
        if (!tsSec) return ""
        var diff = Math.max(0, Math.floor(Date.now() / 1000) - Number(tsSec))
        if (diff < 60) return tr("ahora", "now")
        if (diff < 3600) return Math.floor(diff / 60) + "m"
        if (diff < 86400) return Math.floor(diff / 3600) + "h"
        return Math.floor(diff / 86400) + "d"
    }

    function apiRequest(method, path, payload, callback) {
        var xhr = new XMLHttpRequest()
        xhr.open(method, root.apiBase + path)
        if (payload !== null && payload !== undefined) {
            xhr.setRequestHeader("Content-Type", "application/json")
        }
        xhr.onreadystatechange = function() {
            if (xhr.readyState !== XMLHttpRequest.DONE) return
            if (xhr.status >= 200 && xhr.status < 300) {
                try {
                    var parsed = JSON.parse(xhr.responseText)
                    if (callback) callback(true, parsed)
                } catch (e) {
                    if (callback) callback(false, { error: "Invalid JSON" })
                }
            } else {
                var errObj = { error: "HTTP " + xhr.status }
                try { errObj = JSON.parse(xhr.responseText) } catch (e2) {}
                if (callback) callback(false, errObj)
            }
        }
        xhr.send(payload !== null && payload !== undefined ? JSON.stringify(payload) : null)
    }

    function loadChartRange(sym, rangeKey) {
        root.chartRange = rangeKey
        if (rangeKey === "1D") {
            root.historyChartData = null
            root.chartLoading = false
            return
        }
        var cacheKey = sym + ":" + rangeKey
        if (root.chartCache[cacheKey]) {
            root.historyChartData = root.chartCache[cacheKey]
            root.chartLoading = false
            return
        }
        root.chartLoading = true
        apiRequest("GET", "/chart/" + encodeURIComponent(sym) + "?range=" + encodeURIComponent(rangeKey), null, function(ok, data) {
            root.chartLoading = false
            if (ok && data.chart) {
                root.chartCache[cacheKey] = data.chart
                if (root.primarySymbol === sym && root.chartRange === rangeKey) {
                    root.historyChartData = data.chart
                }
            }
        })
    }

    function tryAutoStartDaemon() {
        var nowMs = Date.now()
        if (nowMs - root.lastAutoStartMs < 15000) return
        root.lastAutoStartMs = nowMs
        root.autoStartAttempted = true
        try {
            if (!root.execDataSource) {
                root.execDataSource = Qt.createQmlObject(
                    'import org.kde.plasma.plasma5support as P5; '
                    + 'P5.DataSource { engine: "executable"; '
                    + 'onNewData: function(src) { disconnectSource(src) } }',
                    root,
                    "autoStartDaemon"
                )
            }
            if (root.execDataSource) {
                root.execDataSource.connectSource("systemctl --user start plasma-stock-pulse.service")
            }
        } catch (e) {
            // Optional helper unavailable; user can start daemon manually
        }
    }

    function triggerTickFlash(sym, dir) {
        if (!sym || dir === 0) return
        var next = Object.assign({}, root.tickFlashMap)
        next[sym] = dir
        root.tickFlashMap = next
        tickFlashClearTimer.restart()
    }

    function applyStatePayload(data) {
        var prevPrimary = root.primarySymbol
        var prevQuotes = root.quotesMap || ({})
        var incomingQuotes = data.quotes || ({})
        for (var sym in incomingQuotes) {
            if (prevQuotes[sym] && incomingQuotes[sym]) {
                var oldP = Number(prevQuotes[sym].price)
                var newP = Number(incomingQuotes[sym].price)
                if (Math.abs(newP - oldP) > 0.0001) {
                    root.triggerTickFlash(sym, newP > oldP ? 1 : -1)
                }
            }
        }

        root.daemonOnline = true
        root.primarySymbol = data.primary_symbol || ""
        root.pinnedSymbols = data.pinned_symbols || []
        root.marketSession = data.session || "CLOSED"
        root.providerMode = data.provider_mode || "yahoo-ws"
        root.lastError = data.last_error || ""
        root.primaryQuote = data.primary_quote || null
        root.quotesMap = incomingQuotes
        root.activeAlerts = data.active_alerts || []
        root.activeAlertsBySymbol = data.active_alerts_by_symbol || ({})
        root.topAlert = data.top_alert || null
        root.unreadNewsMap = data.unread_news || ({})
        root.tickerNewsMap = data.news || ({})
        root.importantNewsMap = data.important_news || ({})
        root.generalNewsList = data.general_news || []

        var cfg = data.config || ({})
        root.symbolsList = cfg.symbols || []
        root.targetAlerts = cfg.target_alerts || []
        root.soundEnabled = cfg.sound_enabled !== false
        if (cfg.alarm_sound !== undefined) {
            root.alarmSound = String(cfg.alarm_sound || "alarm-clock-elapsed")
        }
        if (cfg.alarm_volume !== undefined) {
            root.alarmVolume = Number(cfg.alarm_volume)
        }
        if (cfg.alarm_auto_pause_sec !== undefined) {
            root.alarmAutoPauseSec = Number(cfg.alarm_auto_pause_sec)
        }
        root.newsAlertsEnabled = cfg.news_alerts_enabled !== false
        root.spikeEnabled = cfg.spike ? Boolean(cfg.spike.enabled) : false
        root.spikeWindowPct = cfg.spike ? Number(cfg.spike.window_pct || 2.5) : 2.5

        if (!root.primarySymbol) {
            root.newsScopeTab = 2
        } else if (!prevPrimary && root.primarySymbol) {
            root.newsScopeTab = 0
        }

        root.syncStableNews()

        if (prevPrimary !== root.primarySymbol && root.primarySymbol && root.chartRange !== "1D") {
            root.loadChartRange(root.primarySymbol, root.chartRange)
        }
    }

    function applyTickPayload(msg) {
        if (!msg || !msg.symbol || !msg.quote) return
        var sym = msg.symbol
        var prevQ = root.quotesMap[sym]
        if (prevQ) {
            var oldP = Number(prevQ.price)
            var newP = Number(msg.quote.price)
            if (Math.abs(newP - oldP) > 0.0001) {
                root.triggerTickFlash(sym, newP > oldP ? 1 : -1)
            }
        }
        var nextQuotes = Object.assign({}, root.quotesMap)
        nextQuotes[sym] = msg.quote
        root.quotesMap = nextQuotes
        if (sym === root.primarySymbol) {
            root.primaryQuote = msg.quote
        }
        if (msg.session) {
            root.marketSession = msg.session
        }
        root.daemonOnline = true
    }

    function connectLiveSocket() {
        try {
            if (!root.wsClient) {
                root.wsClient = Qt.createQmlObject(
                    'import QtWebSockets; WebSocket { url: root.wsUrl; active: true; '
                    + 'onStatusChanged: function(st) { '
                    + '  root.wsConnected = (st === WebSocket.Open); '
                    + '  if (st === WebSocket.Error || st === WebSocket.Closed) { wsReconnectTimer.restart() } '
                    + '} '
                    + 'onTextMessageReceived: function(message) { '
                    + '  try { '
                    + '    var obj = JSON.parse(message); '
                    + '    if (obj.type === "tick") { root.applyTickPayload(obj) } '
                    + '    else if (obj.type === "state" && obj.data) { root.applyStatePayload(obj.data) } '
                    + '  } catch (e) {} '
                    + '} }',
                    root,
                    "liveWs"
                )
            } else if (!root.wsConnected) {
                root.wsClient.active = false
                root.wsClient.active = true
            }
        } catch (e) {
            // QtWebSockets not installed; gracefully falls back to 1s HTTP polling
            root.wsConnected = false
        }
    }

    function fetchState() {
        apiRequest("GET", "/state", null, function(ok, data) {
            if (!ok) {
                root.daemonOnline = false
                root.tryAutoStartDaemon()
                return
            }
            root.applyStatePayload(data)
            if (!root.wsConnected) {
                root.connectLiveSocket()
            }
        })
    }

    function runTickerSearch(queryText) {
        var q = queryText.trim()
        if (q.length < 1) {
            root.searchResults = []
            root.showSearchDropdown = false
            return
        }
        apiRequest("GET", "/search?q=" + encodeURIComponent(q), null, function(ok, data) {
            if (ok && data.results && data.results.length > 0) {
                root.searchResults = data.results
                root.showSearchDropdown = true
            } else {
                root.searchResults = []
                root.showSearchDropdown = false
            }
        })
    }

    function addTickerFromSearch(sym, pinToBar) {
        var clean = sym.trim().toUpperCase()
        if (!clean) return
        root.showSearchDropdown = false
        root.searchResults = []
        apiRequest("POST", "/symbols", { symbol: clean, pin: pinToBar, select: true }, function(ok) {
            if (ok) root.fetchState()
        })
    }

    Timer {
        id: pollTimer
        interval: root.wsConnected ? 15000 : 1000
        running: true
        repeat: true
        triggeredOnStart: true
        onTriggered: root.fetchState()
    }

    Timer {
        id: wsReconnectTimer
        interval: 2500
        repeat: false
        onTriggered: if (root.daemonOnline && !root.wsConnected) root.connectLiveSocket()
    }

    Timer {
        id: tickFlashClearTimer
        interval: 550
        repeat: false
        onTriggered: root.tickFlashMap = ({})
    }

    Component.onCompleted: root.connectLiveSocket()

    // =========================================================================
    // COMPACT REPRESENTATION (MULTI-TICKER + MINI SPARKLINE IN KDE BAR)
    // =========================================================================
    compactRepresentation: Item {
        id: compactRoot

        readonly property int pillHeight: Math.max(22, Math.min(compactRoot.height - 4, 28))

        Layout.minimumWidth: Math.max(120, panelTickersRow.implicitWidth + 6)
        Layout.preferredWidth: Math.max(120, panelTickersRow.implicitWidth + 6)
        Layout.fillHeight: true

        MouseArea {
            anchors.fill: parent
            cursorShape: Qt.PointingHandCursor
            property bool wasExpanded: false
            onPressed: wasExpanded = root.expanded
            onClicked: root.expanded = !wasExpanded
        }

        Row {
            id: panelTickersRow
            anchors.centerIn: parent
            spacing: 5

            Repeater {
                model: (root.daemonOnline && root.pinnedSymbols.length > 0) ? root.pinnedSymbols : ["PULSE"]

                delegate: Rectangle {
                    id: tickerPill
                    required property string modelData

                    readonly property bool isPlaceholder: !root.daemonOnline || root.pinnedSymbols.length === 0
                    readonly property var symQuote: !isPlaceholder ? (root.quotesMap[modelData] || null) : null
                    readonly property var symAlarm: !isPlaceholder ? (root.activeAlertsBySymbol[modelData] || null) : null
                    readonly property bool isRinging: symAlarm !== null
                    readonly property int unreadCnt: !isPlaceholder ? Number(root.unreadNewsMap[modelData] || 0) : 0
                    readonly property bool isUp: symQuote ? (symQuote.change_pct >= 0) : true

                    width: pillRow.implicitWidth + 14
                    height: compactRoot.pillHeight
                    radius: 6

                    color: {
                        if (isRinging) return root.alertBgColor(symAlarm.kind)
                        if (pillMouse.containsMouse) return root.colHover
                        return root.isLightTheme
                            ? Qt.rgba(1.0, 1.0, 1.0, 0.90)
                            : Qt.rgba(0.05, 0.05, 0.06, 0.88)
                    }

                    border.width: 1
                    border.color: isRinging ? "#FFFFFF" : root.colHairline

                    Rectangle {
                        anchors.fill: parent
                        radius: parent.radius
                        visible: tickerPill.isRinging
                        color: tickerPill.symAlarm ? root.alertGlowColor(tickerPill.symAlarm.kind) : root.colBear
                        opacity: 0.0

                        SequentialAnimation on opacity {
                            running: tickerPill.isRinging
                            loops: Animation.Infinite
                            NumberAnimation { to: 0.55; duration: 480; easing.type: Easing.InOutSine }
                            NumberAnimation { to: 0.08; duration: 480; easing.type: Easing.InOutSine }
                        }
                    }

                    RowLayout {
                        id: pillRow
                        anchors.centerIn: parent
                        spacing: 6

                        Rectangle {
                            visible: tickerPill.unreadCnt > 0 && !tickerPill.isRinging
                            width: 5
                            height: 5
                            radius: 3
                            color: "#F59E0B"
                        }

                        QQC2.Label {
                            visible: tickerPill.isRinging
                            text: tickerPill.symAlarm ? tickerPill.symAlarm.badge_text : "!"
                            font.bold: true
                            font.pixelSize: 10
                            color: "#FFFFFF"
                        }

                        QQC2.Label {
                            text: tickerPill.modelData
                            font.bold: true
                            font.pixelSize: 11
                            color: tickerPill.isRinging ? "#FFFFFF" : root.colTextPrimary
                        }

                        Canvas {
                            id: miniSpark
                            visible: root.daemonOnline && !tickerPill.isRinging && Boolean(points && points.length >= 2)
                            Layout.preferredWidth: 28
                            Layout.preferredHeight: 14

                            property var points: tickerPill.symQuote ? (tickerPill.symQuote.sparkline || []) : []
                            property bool positive: tickerPill.isUp

                            onPointsChanged: requestPaint()
                            onPositiveChanged: requestPaint()

                            onPaint: {
                                var ctx = getContext("2d")
                                ctx.clearRect(0, 0, width, height)
                                if (!points || points.length < 2) return
                                var minV = points[0], maxV = points[0]
                                for (var i = 1; i < points.length; i++) {
                                    if (points[i] < minV) minV = points[i]
                                    if (points[i] > maxV) maxV = points[i]
                                }
                                var span = maxV - minV
                                if (span < 0.0001) span = 1.0

                                ctx.beginPath()
                                ctx.lineWidth = 1.4
                                ctx.strokeStyle = positive ? "#22C55E" : "#EF4444"
                                for (var j = 0; j < points.length; j++) {
                                    var x = (j / (points.length - 1)) * (width - 2) + 1
                                    var y = (height - 2) - ((points[j] - minV) / span) * (height - 4) + 1
                                    if (j === 0) ctx.moveTo(x, y)
                                    else ctx.lineTo(x, y)
                                }
                                ctx.stroke()
                            }
                        }

                        QQC2.Label {
                            readonly property int flashDir: Number(root.tickFlashMap[tickerPill.modelData] || 0)
                            text: {
                                if (!root.daemonOnline) {
                                    return (Date.now() - root.lastAutoStartMs < 6000) ? "..." : "OFF"
                                }
                                if (tickerPill.isPlaceholder) return root.tr("Mercado", "Market")
                                if (!tickerPill.symQuote) return "..."
                                return "$" + Number(tickerPill.symQuote.price).toFixed(2)
                            }
                            font.bold: true
                            font.pixelSize: 11
                            font.family: "monospace"
                            color: {
                                if (tickerPill.isRinging) return "#FFFFFF"
                                if (flashDir > 0) return root.colBull
                                if (flashDir < 0) return root.colBear
                                return root.colTextPrimary
                            }
                            Behavior on color { ColorAnimation { duration: 180 } }
                        }

                        QQC2.Label {
                            visible: root.daemonOnline && tickerPill.symQuote !== null && !tickerPill.isRinging
                            text: {
                                if (!tickerPill.symQuote) return ""
                                var p = Number(tickerPill.symQuote.change_pct)
                                return (p >= 0 ? "+" : "") + p.toFixed(2) + "%"
                            }
                            font.bold: true
                            font.pixelSize: 10
                            color: tickerPill.isUp ? root.colBull : root.colBear
                        }

                        QQC2.Label {
                            visible: root.daemonOnline
                                && tickerPill.symQuote !== null
                                && root.sessionShort(tickerPill.symQuote.session) !== ""
                                && !tickerPill.isRinging
                            text: tickerPill.symQuote ? root.sessionShort(tickerPill.symQuote.session) : ""
                            font.pixelSize: 8
                            font.bold: true
                            color: root.colTextMuted
                        }
                    }

                    MouseArea {
                        id: pillMouse
                        anchors.fill: parent
                        hoverEnabled: true
                        cursorShape: Qt.PointingHandCursor
                        property bool wasExpanded: false

                        onPressed: wasExpanded = root.expanded
                        onClicked: {
                            if (tickerPill.isPlaceholder) {
                                root.expanded = !wasExpanded
                                return
                            }
                            var clickedSym = tickerPill.modelData
                            var switching = clickedSym !== root.primarySymbol
                            if (switching) {
                                root.apiRequest("POST", "/primary", { symbol: clickedSym }, function() {
                                    root.fetchState()
                                })
                            }
                            if (tickerPill.unreadCnt > 0) {
                                root.apiRequest("POST", "/news/read", { symbol: clickedSym }, function() {
                                    root.fetchState()
                                })
                            }
                            root.expanded = switching ? true : !wasExpanded
                        }
                    }
                }
            }
        }
    }

    // =========================================================================
    // FULL REPRESENTATION: TOP NEWS (TRUE MASONRY / LIST) + BOTTOM (CHART | ALARMS)
    // =========================================================================
    fullRepresentation: Rectangle {
        id: fullRoot
        Layout.minimumWidth: 560
        Layout.minimumHeight: 480
        Layout.preferredWidth: (Plasmoid.configuration.popupWidth >= 560)
            ? Plasmoid.configuration.popupWidth
            : root.adaptivePopupWidth
        Layout.preferredHeight: (Plasmoid.configuration.popupHeight >= 480)
            ? Plasmoid.configuration.popupHeight
            : 600

        color: root.colCanvas
        radius: 10

        property bool allowSaveSize: false
        property int initialOpenWidth: 0
        property int initialOpenHeight: 0

        Timer {
            id: enableSaveTimer
            interval: 450
            repeat: false
            onTriggered: {
                fullRoot.initialOpenWidth = Math.round(fullRoot.width)
                fullRoot.initialOpenHeight = Math.round(fullRoot.height)
                fullRoot.allowSaveSize = true
            }
        }

        Timer {
            id: saveSizeTimer
            interval: 350
            repeat: false
            onTriggered: {
                if (!root.expanded || !fullRoot.allowSaveSize) return
                var maxH = Math.max(520, (Screen.height > 0 ? Screen.height : 1080) - 96)
                var w = Math.round(fullRoot.width)
                var h = Math.min(maxH, Math.round(fullRoot.height))
                // Only persist when the user genuinely resized (>16px delta), avoiding Plasma frame-padding creep
                if (w >= 560 && h >= 480 && (Math.abs(w - fullRoot.initialOpenWidth) > 16 || Math.abs(h - fullRoot.initialOpenHeight) > 16)) {
                    fullRoot.initialOpenWidth = w
                    fullRoot.initialOpenHeight = h
                    if (Plasmoid.configuration.popupWidth !== w) {
                        Plasmoid.configuration.popupWidth = w
                    }
                    if (Plasmoid.configuration.popupHeight !== h) {
                        Plasmoid.configuration.popupHeight = h
                    }
                }
            }
        }

        Connections {
            target: root
            function onExpandedChanged() {
                if (root.expanded) {
                    fullRoot.allowSaveSize = false
                    enableSaveTimer.restart()
                } else {
                    fullRoot.allowSaveSize = false
                    root.viewMenuOpen = false
                    root.langMenuOpen = false
                }
            }
        }

        onWidthChanged: if (allowSaveSize && root.expanded) saveSizeTimer.restart()
        onHeightChanged: if (allowSaveSize && root.expanded) saveSizeTimer.restart()

        Timer {
            id: searchDebounce
            interval: 260
            repeat: false
            onTriggered: root.runTickerSearch(searchInput.text)
        }

        ColumnLayout {
            anchors.fill: parent
            anchors.margins: 12
            spacing: 10

            // -----------------------------------------------------------------
            // 1. TOP HEADER: WATCHLIST + AUTOCOMPLETE + VIEW DROPDOWN + REFRESH
            // -----------------------------------------------------------------
            RowLayout {
                Layout.fillWidth: true
                spacing: 7

                Flickable {
                    Layout.fillWidth: true
                    height: 30
                    contentWidth: chipsRow.implicitWidth
                    contentHeight: 30
                    clip: true
                    flickableDirection: Flickable.HorizontalFlick

                    Row {
                        id: chipsRow
                        anchors.verticalCenter: parent.verticalCenter
                        spacing: 6

                        Repeater {
                            model: root.symbolsList

                            delegate: Rectangle {
                                id: chip
                                required property string modelData
                                readonly property bool selected: modelData === root.primarySymbol
                                readonly property bool pinned: root.isPinned(modelData)
                                readonly property var q: root.quotesMap[modelData] || null
                                readonly property int unread: Number(root.unreadNewsMap[modelData] || 0)

                                height: 28
                                width: chipInner.implicitWidth + 12
                                radius: 6
                                color: selected ? root.colHover : root.colSurface
                                border.width: 1
                                border.color: selected ? root.colTextSecondary : root.colHairline

                                RowLayout {
                                    id: chipInner
                                    anchors.centerIn: parent
                                    spacing: 5

                                    Item {
                                        implicitWidth: symLabelRow.implicitWidth
                                        implicitHeight: symLabelRow.implicitHeight

                                        RowLayout {
                                            id: symLabelRow
                                            spacing: 4
                                            Rectangle {
                                                visible: chip.unread > 0
                                                width: 5
                                                height: 5
                                                radius: 3
                                                color: "#F59E0B"
                                            }
                                            QQC2.Label {
                                                text: chip.modelData
                                                font.bold: true
                                                font.pixelSize: 11
                                                color: root.colTextPrimary
                                            }
                                            QQC2.Label {
                                                visible: chip.q !== null
                                                text: chip.q ? ("$" + Number(chip.q.price).toFixed(2)) : ""
                                                font.pixelSize: 10
                                                font.family: "monospace"
                                                color: chip.q && chip.q.change_pct >= 0 ? root.colBull : root.colBear
                                            }
                                        }

                                        MouseArea {
                                            anchors.fill: parent
                                            cursorShape: Qt.PointingHandCursor
                                            onClicked: {
                                                root.apiRequest("POST", "/primary", { symbol: chip.modelData }, function() {
                                                    root.fetchState()
                                                })
                                                if (chip.unread > 0) {
                                                    root.apiRequest("POST", "/news/read", { symbol: chip.modelData }, null)
                                                }
                                            }
                                        }
                                    }

                                    Rectangle {
                                        width: 17
                                        height: 17
                                        radius: 4
                                        color: chip.pinned ? root.colSurfaceAlt : "transparent"

                                        QQC2.Label {
                                            anchors.centerIn: parent
                                            text: chip.pinned ? "●" : "○"
                                            font.pixelSize: 9
                                            color: chip.pinned ? root.colTextPrimary : root.colTextMuted
                                        }
                                        MouseArea {
                                            id: pinMa
                                            anchors.fill: parent
                                            hoverEnabled: true
                                            cursorShape: Qt.PointingHandCursor
                                            onClicked: {
                                                root.apiRequest("POST", "/symbols/" + chip.modelData + "/pin", {}, function() {
                                                    root.fetchState()
                                                })
                                            }
                                        }
                                        QQC2.ToolTip.visible: pinMa.containsMouse
                                        QQC2.ToolTip.text: chip.pinned
                                            ? root.tr("Fijado en barra (clic para quitar)", "Pinned in bar (click to unpin)")
                                            : root.tr("Fijar en la barra", "Pin to panel bar")
                                    }

                                    Rectangle {
                                        visible: root.symbolsList.length > 0
                                        width: 16
                                        height: 16
                                        radius: 4
                                        color: delSymMa.containsMouse ? Qt.rgba(0.94, 0.27, 0.27, 0.16) : "transparent"

                                        QQC2.Label {
                                            anchors.centerIn: parent
                                            text: "×"
                                            font.pixelSize: 11
                                            color: delSymMa.containsMouse ? root.colBear : root.colTextMuted
                                        }
                                        MouseArea {
                                            id: delSymMa
                                            anchors.fill: parent
                                            hoverEnabled: true
                                            cursorShape: Qt.PointingHandCursor
                                            onClicked: {
                                                root.apiRequest("DELETE", "/symbols/" + chip.modelData, null, function() {
                                                    root.fetchState()
                                                })
                                            }
                                        }
                                        QQC2.ToolTip.visible: delSymMa.containsMouse
                                        QQC2.ToolTip.text: root.tr("Eliminar ", "Remove ") + chip.modelData
                                    }
                                }
                            }
                        }
                    }
                }

                // Autocomplete Ticker Search
                Item {
                    Layout.preferredWidth: 195
                    height: 28

                    Rectangle {
                        anchors.fill: parent
                        radius: 6
                        color: root.colSurface
                        border.width: 1
                        border.color: searchInput.activeFocus ? root.colTextSecondary : root.colHairline

                        RowLayout {
                            anchors.fill: parent
                            anchors.leftMargin: 8
                            anchors.rightMargin: 6
                            spacing: 4

                            QQC2.TextField {
                                id: searchInput
                                Layout.fillWidth: true
                                background: null
                                color: root.colTextPrimary
                                placeholderTextColor: root.colTextMuted
                                placeholderText: root.tr("Añadir ticker...", "Add ticker...")
                                font.pixelSize: 11
                                onTextEdited: searchDebounce.restart()
                                onAccepted: {
                                    if (root.searchResults.length > 0) {
                                        root.addTickerFromSearch(root.searchResults[0].symbol, true)
                                    } else {
                                        root.addTickerFromSearch(text, true)
                                    }
                                    text = ""
                                }
                            }

                            QQC2.Label {
                                visible: searchInput.text.length > 0
                                text: "×"
                                font.pixelSize: 12
                                color: root.colTextMuted
                                MouseArea {
                                    anchors.fill: parent
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: {
                                        searchInput.text = ""
                                        root.searchResults = []
                                        root.showSearchDropdown = false
                                    }
                                }
                            }
                        }
                    }
                }

                // Language icon dropdown button right next to Add Ticker
                Rectangle {
                    id: langBtn
                    height: 28
                    implicitWidth: langBtnRow.implicitWidth + 12
                    radius: 6
                    color: root.langMenuOpen ? root.colHover : root.colSurface
                    border.width: 1
                    border.color: root.langMenuOpen ? root.colTextSecondary : root.colHairline

                    RowLayout {
                        id: langBtnRow
                        anchors.centerIn: parent
                        spacing: 4

                        Kirigami.Icon {
                            source: "globe-symbolic"
                            isMask: true
                            implicitWidth: 14
                            implicitHeight: 14
                            color: root.colTextSecondary
                        }
                        QQC2.Label {
                            text: root.lang.toUpperCase()
                            font.pixelSize: 10
                            font.bold: true
                            color: root.colTextPrimary
                        }
                    }
                    MouseArea {
                        id: langBtnMa
                        anchors.fill: parent
                        hoverEnabled: true
                        cursorShape: Qt.PointingHandCursor
                        onClicked: {
                            root.showSearchDropdown = false
                            root.viewMenuOpen = false
                            root.langMenuOpen = !root.langMenuOpen
                        }
                    }
                    QQC2.ToolTip.visible: langBtnMa.containsMouse
                    QQC2.ToolTip.text: root.tr("Idioma", "Language")
                }

                // Vista / View Dropdown Trigger
                Rectangle {
                    id: vistaBtn
                    height: 28
                    implicitWidth: vistaLbl.implicitWidth + 16
                    radius: 6
                    color: root.viewMenuOpen ? root.colHover : root.colSurface
                    border.width: 1
                    border.color: root.viewMenuOpen ? root.colTextSecondary : root.colHairline

                    QQC2.Label {
                        id: vistaLbl
                        anchors.centerIn: parent
                        text: root.tr("Vista ", "View ") + (root.viewMenuOpen ? "▴" : "▾")
                        font.pixelSize: 10
                        font.bold: root.viewMenuOpen
                        color: root.colTextPrimary
                    }
                    MouseArea {
                        anchors.fill: parent
                        cursorShape: Qt.PointingHandCursor
                        onClicked: {
                            root.showSearchDropdown = false
                            root.langMenuOpen = false
                            root.viewMenuOpen = !root.viewMenuOpen
                        }
                    }
                }

                // Refresh button
                Rectangle {
                    width: 28
                    height: 28
                    radius: 6
                    color: refMa.containsMouse ? root.colHover : root.colSurface
                    border.width: 1
                    border.color: root.colHairline

                    QQC2.Label {
                        anchors.centerIn: parent
                        text: "↻"
                        font.pixelSize: 13
                        color: root.colTextSecondary
                    }
                    MouseArea {
                        id: refMa
                        anchors.fill: parent
                        hoverEnabled: true
                        cursorShape: Qt.PointingHandCursor
                        onClicked: root.apiRequest("POST", "/refresh", {}, function() { root.fetchState() })
                    }
                    QQC2.ToolTip.visible: refMa.containsMouse
                    QQC2.ToolTip.text: root.tr("Actualizar", "Refresh")
                }
            }

            // -----------------------------------------------------------------
            // 2. UPPER SECTION: FULL-WIDTH NEWS (TRUE MASONRY OR COMPACT LIST)
            // -----------------------------------------------------------------
            Rectangle {
                Layout.fillWidth: true
                Layout.fillHeight: true
                Layout.minimumHeight: 210
                radius: 9
                color: root.colSurface
                border.width: 1
                border.color: root.colHairline

                ColumnLayout {
                    anchors.fill: parent
                    anchors.margins: 10
                    spacing: 8

                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 16

                        Repeater {
                            model: root.hasTicker ? [
                                { idx: 0, label: root.tr("Destacadas", "Featured") },
                                { idx: 1, label: root.primarySymbol },
                                { idx: 2, label: root.tr("Mercado", "Market") }
                            ] : [
                                { idx: 2, label: root.tr("Mercado", "Market") }
                            ]
                            delegate: Item {
                                required property var modelData
                                readonly property bool active: root.newsScopeTab === modelData.idx
                                implicitWidth: tabLbl.implicitWidth + 4
                                height: 24

                                QQC2.Label {
                                    id: tabLbl
                                    anchors.top: parent.top
                                    anchors.horizontalCenter: parent.horizontalCenter
                                    text: modelData.label
                                    font.pixelSize: 12
                                    font.bold: active
                                    color: active ? root.colTextPrimary : root.colTextMuted
                                }

                                Rectangle {
                                    visible: active
                                    anchors.bottom: parent.bottom
                                    anchors.left: parent.left
                                    anchors.right: parent.right
                                    height: 2
                                    radius: 1
                                    color: root.colTextPrimary
                                }

                                MouseArea {
                                    anchors.fill: parent
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: root.newsScopeTab = modelData.idx
                                }
                            }
                        }

                        Item { Layout.fillWidth: true }

                        Rectangle {
                            visible: root.primaryUnreadNews > 0
                            height: 20
                            implicitWidth: clrLbl.implicitWidth + 10
                            radius: 4
                            color: root.colSurfaceAlt
                            border.width: 1
                            border.color: root.colHairline

                            QQC2.Label {
                                id: clrLbl
                                anchors.centerIn: parent
                                text: root.primaryUnreadNews + root.tr(" nuevas · Marcar leídas", " new · Mark read")
                                font.pixelSize: 9
                                color: root.colTextSecondary
                            }
                            MouseArea {
                                anchors.fill: parent
                                cursorShape: Qt.PointingHandCursor
                                onClicked: {
                                    root.apiRequest("POST", "/news/read", { symbol: root.primarySymbol }, function() {
                                        root.fetchState()
                                    })
                                }
                            }
                        }
                    }

                    Rectangle {
                        Layout.fillWidth: true
                        Layout.preferredHeight: 1
                        color: root.colHairline
                    }

                    Item {
                        id: newsViewport
                        Layout.fillWidth: true
                        Layout.fillHeight: true
                        clip: true

                        QQC2.Label {
                            anchors.centerIn: parent
                            visible: root.stableNewsList.length === 0
                            text: root.newsScopeTab === 2
                                ? root.tr("Cargando noticias del mercado...", "Loading market news...")
                                : (root.tr("Sin noticias recientes para ", "No recent news for ") + root.primarySymbol)
                            color: root.colTextMuted
                            font.pixelSize: 11
                        }

                        // MODE A: TRUE MASONRY (2 or 3 independent tight columns, zero vertical gaps)
                        Flickable {
                            id: mosaicFlick
                            visible: root.newsLayout === "mosaic" && root.stableNewsList.length > 0
                            anchors.fill: parent
                            contentWidth: width
                            contentHeight: masonryRow.implicitHeight + 6
                            boundsBehavior: Flickable.StopAtBounds
                            clip: true

                            readonly property int colCount: width >= 720 ? 3 : 2
                            readonly property int colSpacing: 8
                            readonly property int colWidth: Math.max(160, Math.floor((width - 10 - (colCount - 1) * colSpacing) / colCount))
                            readonly property var columnsData: root.newsLayout === "mosaic"
                                ? root.buildMasonryColumns(root.stableNewsList, colCount)
                                : []

                            QQC2.ScrollBar.vertical: QQC2.ScrollBar {
                                policy: QQC2.ScrollBar.AsNeeded
                            }

                            Row {
                                id: masonryRow
                                spacing: mosaicFlick.colSpacing

                                Repeater {
                                    model: mosaicFlick.columnsData

                                    delegate: Column {
                                        id: masonryCol
                                        required property var modelData
                                        width: mosaicFlick.colWidth
                                        spacing: 8

                                        Repeater {
                                            model: masonryCol.modelData

                                            delegate: Rectangle {
                                                id: mosaicCard
                                                required property var modelData
                                                readonly property bool hasThumb: Boolean(modelData.thumbnail_url && modelData.thumbnail_url.length > 0) && mThumb.status !== Image.Error

                                                width: masonryCol.width
                                                height: mosaicCardCol.implicitHeight + 16
                                                radius: 7
                                                color: mMa.containsMouse ? root.colHover : root.colSurfaceAlt
                                                border.width: 1
                                                border.color: root.colHairline

                                                ColumnLayout {
                                                    id: mosaicCardCol
                                                    anchors.left: parent.left
                                                    anchors.right: parent.right
                                                    anchors.top: parent.top
                                                    anchors.margins: 8
                                                    spacing: 5

                                                    Rectangle {
                                                        visible: mosaicCard.hasThumb
                                                        Layout.fillWidth: true
                                                        Layout.preferredHeight: 86
                                                        radius: 5
                                                        color: root.colCanvas
                                                        clip: true

                                                        Image {
                                                            id: mThumb
                                                            anchors.fill: parent
                                                            source: root.proxyThumb(modelData.thumbnail_url)
                                                            fillMode: Image.PreserveAspectCrop
                                                            asynchronous: true
                                                            cache: true
                                                        }
                                                    }

                                                    RowLayout {
                                                        Layout.fillWidth: true
                                                        spacing: 5
                                                        QQC2.Label {
                                                            text: modelData.source || ""
                                                            font.pixelSize: 9
                                                            font.bold: modelData.source_tier === 1
                                                            color: modelData.source_tier === 1
                                                                ? root.colTextPrimary
                                                                : root.colTextSecondary
                                                            elide: Text.ElideRight
                                                            Layout.maximumWidth: 130
                                                        }
                                                        QQC2.Label {
                                                            text: "· " + root.relativeAge(modelData.published_ts)
                                                            font.pixelSize: 9
                                                            color: root.colTextMuted
                                                        }
                                                        QQC2.Label {
                                                            visible: Number(modelData.corroborated_by || 1) >= 2
                                                            text: "· " + modelData.corroborated_by + "m"
                                                            font.pixelSize: 9
                                                            color: root.colTextSecondary
                                                        }
                                                        Item { Layout.fillWidth: true }
                                                    }

                                                    QQC2.Label {
                                                        Layout.fillWidth: true
                                                        text: modelData.title || ""
                                                        font.pixelSize: 11
                                                        font.bold: true
                                                        color: root.colTextPrimary
                                                        wrapMode: Text.WordWrap
                                                        maximumLineCount: 3
                                                        elide: Text.ElideRight
                                                    }

                                                    QQC2.Label {
                                                        visible: Boolean(modelData.summary && modelData.summary.length > 0)
                                                        Layout.fillWidth: true
                                                        text: modelData.summary || ""
                                                        font.pixelSize: 10
                                                        color: root.colTextSecondary
                                                        wrapMode: Text.WordWrap
                                                        maximumLineCount: 2
                                                        elide: Text.ElideRight
                                                    }
                                                }

                                                MouseArea {
                                                    id: mMa
                                                    anchors.fill: parent
                                                    hoverEnabled: true
                                                    cursorShape: Qt.PointingHandCursor
                                                    onClicked: Qt.openUrlExternally(modelData.url)
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        // MODE B: FULL-WIDTH LIST (left-aligned thumbnail right next to headline)
                        ListView {
                            id: newsListView
                            visible: root.newsLayout === "list" && root.stableNewsList.length > 0
                            anchors.fill: parent
                            clip: true
                            model: root.newsLayout === "list" ? root.stableNewsList : []
                            spacing: 0
                            boundsBehavior: Flickable.StopAtBounds

                            QQC2.ScrollBar.vertical: QQC2.ScrollBar {
                                policy: QQC2.ScrollBar.AsNeeded
                            }

                            delegate: Item {
                                id: newsDelegate
                                required property var modelData
                                required property int index

                                width: Math.max(240, newsListView.width - 10)
                                height: Math.max(54, newsContentRow.implicitHeight + 16)

                                Rectangle {
                                    anchors.fill: parent
                                    radius: 6
                                    color: nMa.containsMouse ? root.colHover : "transparent"
                                }

                                RowLayout {
                                    id: newsContentRow
                                    anchors.left: parent.left
                                    anchors.right: parent.right
                                    anchors.verticalCenter: parent.verticalCenter
                                    anchors.leftMargin: 6
                                    anchors.rightMargin: 6
                                    spacing: 10

                                    Rectangle {
                                        visible: Boolean(modelData.thumbnail_url && modelData.thumbnail_url.length > 0) && thumbImg.status !== Image.Error
                                        Layout.preferredWidth: 84
                                        Layout.preferredHeight: 56
                                        Layout.alignment: Qt.AlignVCenter
                                        radius: 5
                                        color: root.colSurfaceAlt
                                        clip: true

                                        Image {
                                            id: thumbImg
                                            anchors.fill: parent
                                            source: root.proxyThumb(modelData.thumbnail_url)
                                            fillMode: Image.PreserveAspectCrop
                                            asynchronous: true
                                            cache: true
                                        }
                                    }

                                    ColumnLayout {
                                        Layout.fillWidth: true
                                        spacing: 3

                                        RowLayout {
                                            Layout.fillWidth: true
                                            spacing: 6

                                            QQC2.Label {
                                                text: modelData.source || ""
                                                font.pixelSize: 10
                                                font.bold: modelData.source_tier === 1
                                                color: modelData.source_tier === 1
                                                    ? root.colTextPrimary
                                                    : root.colTextSecondary
                                            }

                                            QQC2.Label {
                                                text: "· " + root.relativeAge(modelData.published_ts)
                                                font.pixelSize: 10
                                                color: root.colTextMuted
                                            }

                                            QQC2.Label {
                                                visible: Number(modelData.corroborated_by || 1) >= 2
                                                text: "· " + modelData.corroborated_by + root.tr(" medios", " sources")
                                                font.pixelSize: 9
                                                color: root.colTextSecondary
                                            }

                                            Item { Layout.fillWidth: true }
                                        }

                                        QQC2.Label {
                                            Layout.fillWidth: true
                                            text: modelData.title || ""
                                            font.pixelSize: 12
                                            font.bold: true
                                            color: root.colTextPrimary
                                            wrapMode: Text.WordWrap
                                            maximumLineCount: 2
                                            elide: Text.ElideRight
                                        }

                                        QQC2.Label {
                                            visible: Boolean(modelData.summary && modelData.summary.length > 0)
                                            Layout.fillWidth: true
                                            text: modelData.summary || ""
                                            font.pixelSize: 10
                                            color: root.colTextSecondary
                                            wrapMode: Text.WordWrap
                                            maximumLineCount: 2
                                            elide: Text.ElideRight
                                        }
                                    }
                                }

                                Rectangle {
                                    visible: newsDelegate.index < newsListView.count - 1
                                    anchors.left: parent.left
                                    anchors.right: parent.right
                                    anchors.bottom: parent.bottom
                                    anchors.leftMargin: 6
                                    anchors.rightMargin: 6
                                    height: 1
                                    color: root.colHairline
                                }

                                MouseArea {
                                    id: nMa
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: Qt.openUrlExternally(modelData.url)
                                }
                            }
                        }
                    }
                }
            }

            // -----------------------------------------------------------------
            // 3. LOWER SECTION: EMPTY PROMPT (MARKET-ONLY) OR 2-COL CHART + ALARMS
            // -----------------------------------------------------------------
            Rectangle {
                visible: !root.hasTicker
                Layout.fillWidth: true
                height: 44
                radius: 9
                color: root.colSurface
                border.width: 1
                border.color: root.colHairline

                QQC2.Label {
                    anchors.centerIn: parent
                    text: root.tr(
                        "Añade un ticker arriba (ej. NVDA, AAPL, QQQ) para ver precio en vivo, gráfico y alarmas.",
                        "Add a ticker above (e.g. NVDA, AAPL, QQQ) to track live price, chart, and alarms."
                    )
                    font.pixelSize: 11
                    color: root.colTextSecondary
                }
            }

            Rectangle {
                visible: root.hasTicker
                Layout.fillWidth: true
                Layout.preferredHeight: 238
                Layout.minimumHeight: 215
                radius: 9
                color: root.colSurface
                border.width: 1
                border.color: root.hasRingingAlarm ? root.colBear : root.colHairline

                RowLayout {
                    anchors.fill: parent
                    anchors.margins: 10
                    spacing: 12

                    // --- BOTTOM LEFT: LIVE PRICE + MULTI-RANGE CACHED CHART ---
                    ColumnLayout {
                        Layout.preferredWidth: Math.max(250, Math.round(fullRoot.width * 0.43))
                        Layout.fillHeight: true
                        spacing: 5

                        RowLayout {
                            Layout.fillWidth: true
                            spacing: 6
                            ColumnLayout {
                                Layout.fillWidth: true
                                spacing: 1
                                QQC2.Label {
                                    text: root.primarySymbol
                                    font.pixelSize: 15
                                    font.bold: true
                                    color: root.colTextPrimary
                                }
                                QQC2.Label {
                                    visible: Boolean(root.primaryQuote && root.primaryQuote.short_name)
                                    text: root.primaryQuote ? root.primaryQuote.short_name : ""
                                    font.pixelSize: 10
                                    color: root.colTextMuted
                                    elide: Text.ElideRight
                                    Layout.fillWidth: true
                                }
                            }

                            RowLayout {
                                spacing: 4
                                Rectangle {
                                    width: 6
                                    height: 6
                                    radius: 3
                                    color: root.marketSession === "REGULAR"
                                        ? root.colBull
                                        : (root.marketSession === "CLOSED" ? root.colTextMuted : root.colTextSecondary)
                                }
                                QQC2.Label {
                                    text: root.sessionLabel(root.marketSession)
                                    font.pixelSize: 10
                                    color: root.colTextSecondary
                                }
                            }
                        }

                        // Price + Period Delta + Timeframe Pills (1D | 1W | 1M | 1Y | 5Y)
                        RowLayout {
                            Layout.fillWidth: true
                            spacing: 6
                            QQC2.Label {
                                text: root.primaryQuote
                                    ? ("$" + Number(root.primaryQuote.price).toFixed(2))
                                    : "..."
                                font.pixelSize: 22
                                font.bold: true
                                font.family: "monospace"
                                color: root.colTextPrimary
                            }
                            Rectangle {
                                visible: root.primaryQuote !== null
                                radius: 5
                                color: root.activeChartChangePct >= 0
                                    ? Qt.rgba(0.13, 0.77, 0.37, 0.14)
                                    : Qt.rgba(0.94, 0.27, 0.27, 0.14)
                                implicitWidth: deltaLbl.implicitWidth + 8
                                implicitHeight: deltaLbl.implicitHeight + 3

                                QQC2.Label {
                                    id: deltaLbl
                                    anchors.centerIn: parent
                                    text: {
                                        var p = Number(root.activeChartChangePct)
                                        var s = p >= 0 ? "+" : ""
                                        return s + p.toFixed(2) + "%"
                                    }
                                    font.pixelSize: 10
                                    font.bold: true
                                    color: root.activeChartChangePct >= 0 ? root.colBull : root.colBear
                                }
                            }

                            Item { Layout.fillWidth: true }

                            // Cached chart timeframe pills
                            Row {
                                spacing: 2
                                Repeater {
                                    model: [
                                        { key: "1D", es: "1D", en: "1D" },
                                        { key: "1W", es: "1S", en: "1W" },
                                        { key: "1M", es: "1M", en: "1M" },
                                        { key: "1Y", es: "1A", en: "1Y" },
                                        { key: "5Y", es: "5A", en: "5Y" }
                                    ]
                                    delegate: Rectangle {
                                        required property var modelData
                                        readonly property bool active: root.chartRange === modelData.key
                                        height: 19
                                        width: tfLbl.implicitWidth + 8
                                        radius: 4
                                        color: active ? root.colHover : "transparent"
                                        border.width: active ? 1 : 0
                                        border.color: root.colTextMuted

                                        QQC2.Label {
                                            id: tfLbl
                                            anchors.centerIn: parent
                                            text: root.lang === "en" ? modelData.en : modelData.es
                                            font.pixelSize: 9
                                            font.bold: active
                                            color: active ? root.colTextPrimary : root.colTextMuted
                                        }
                                        MouseArea {
                                            anchors.fill: parent
                                            cursorShape: Qt.PointingHandCursor
                                            onClicked: root.loadChartRange(root.primarySymbol, modelData.key)
                                        }
                                    }
                                }
                            }
                        }

                        // Real Area/Line Chart (supports 1D live + cached 1W/1M/1Y/5Y)
                        Canvas {
                            id: mainChartCanvas
                            Layout.fillWidth: true
                            Layout.fillHeight: true
                            Layout.minimumHeight: 82

                            property var points: root.activeChartPoints
                            property double prevClose: root.activeChartRef
                            property bool positive: root.activeChartChangePct >= 0
                            property var alerts: root.chartRange === "1D" ? root.filteredTargetAlerts : []

                            onPointsChanged: requestPaint()
                            onPrevCloseChanged: requestPaint()
                            onPositiveChanged: requestPaint()
                            onAlertsChanged: requestPaint()
                            onWidthChanged: requestPaint()
                            onHeightChanged: requestPaint()

                            onPaint: {
                                var ctx = getContext("2d")
                                ctx.clearRect(0, 0, width, height)
                                if (!points || points.length < 2) return

                                var padTop = 6
                                var padBottom = 6
                                var drawH = height - padTop - padBottom
                                if (drawH <= 4) return

                                var minV = points[0], maxV = points[0]
                                for (var i = 1; i < points.length; i++) {
                                    if (points[i] < minV) minV = points[i]
                                    if (points[i] > maxV) maxV = points[i]
                                }
                                if (prevClose > 0) {
                                    if (prevClose < minV) minV = prevClose
                                    if (prevClose > maxV) maxV = prevClose
                                }
                                var span = maxV - minV
                                if (span < 0.0001) span = 1.0

                                function mapY(val) {
                                    return padTop + drawH - ((val - minV) / span) * drawH
                                }

                                if (prevClose > 0) {
                                    var py = mapY(prevClose)
                                    ctx.save()
                                    ctx.strokeStyle = "rgba(161, 161, 170, 0.30)"
                                    ctx.lineWidth = 1
                                    ctx.setLineDash([3, 3])
                                    ctx.beginPath()
                                    ctx.moveTo(0, py)
                                    ctx.lineTo(width, py)
                                    ctx.stroke()
                                    ctx.restore()
                                }

                                if (alerts && alerts.length > 0) {
                                    for (var a = 0; a < alerts.length; a++) {
                                        var tp = Number(alerts[a].target_price)
                                        if (tp >= minV && tp <= maxV) {
                                            var ty = mapY(tp)
                                            ctx.save()
                                            ctx.strokeStyle = alerts[a].direction === "above"
                                                ? "rgba(34, 197, 94, 0.45)"
                                                : "rgba(239, 68, 68, 0.45)"
                                            ctx.lineWidth = 1
                                            ctx.setLineDash([2, 3])
                                            ctx.beginPath()
                                            ctx.moveTo(0, ty)
                                            ctx.lineTo(width, ty)
                                            ctx.stroke()
                                            ctx.restore()
                                        }
                                    }
                                }

                                var lineColor = positive ? "#22C55E" : "#EF4444"
                                var grad = ctx.createLinearGradient(0, padTop, 0, height)
                                grad.addColorStop(0, positive ? "rgba(34, 197, 94, 0.22)" : "rgba(239, 68, 68, 0.22)")
                                grad.addColorStop(1, "rgba(0, 0, 0, 0.0)")

                                ctx.beginPath()
                                for (var j = 0; j < points.length; j++) {
                                    var x = (j / (points.length - 1)) * (width - 2) + 1
                                    var y = mapY(points[j])
                                    if (j === 0) ctx.moveTo(x, y)
                                    else ctx.lineTo(x, y)
                                }
                                ctx.lineTo(width - 1, height)
                                ctx.lineTo(1, height)
                                ctx.closePath()
                                ctx.fillStyle = grad
                                ctx.fill()

                                ctx.beginPath()
                                ctx.lineWidth = 1.7
                                ctx.strokeStyle = lineColor
                                for (var k = 0; k < points.length; k++) {
                                    var lx = (k / (points.length - 1)) * (width - 2) + 1
                                    var ly = mapY(points[k])
                                    if (k === 0) ctx.moveTo(lx, ly)
                                    else ctx.lineTo(lx, ly)
                                }
                                ctx.stroke()

                                var lastX = width - 2
                                var lastY = mapY(points[points.length - 1])
                                ctx.beginPath()
                                ctx.arc(lastX, lastY, 2.6, 0, Math.PI * 2)
                                ctx.fillStyle = lineColor
                                ctx.fill()
                            }
                        }

                        RowLayout {
                            Layout.fillWidth: true
                            visible: root.primaryQuote !== null

                            QQC2.Label {
                                text: root.activeChartLow > 0 ? ("Min $" + root.activeChartLow.toFixed(2)) : ""
                                font.pixelSize: 9
                                font.family: "monospace"
                                color: root.colTextMuted
                            }
                            Item { Layout.fillWidth: true }
                            QQC2.Label {
                                text: root.chartLoading
                                    ? root.tr("Cargando...", "Loading...")
                                    : (root.activeChartRef > 0 ? ("Ref $" + root.activeChartRef.toFixed(2)) : "")
                                font.pixelSize: 9
                                font.family: "monospace"
                                color: root.colTextMuted
                            }
                            Item { Layout.fillWidth: true }
                            QQC2.Label {
                                text: root.activeChartHigh > 0 ? ("Max $" + root.activeChartHigh.toFixed(2)) : ""
                                font.pixelSize: 9
                                font.family: "monospace"
                                color: root.colTextMuted
                            }
                        }
                    }

                    Rectangle {
                        Layout.fillHeight: true
                        Layout.preferredWidth: 1
                        color: root.colHairline
                    }

                    // --- BOTTOM RIGHT: ALARMS + AUTO-PAUSE + COLLAPSIBLE VOLUME ---
                    ColumnLayout {
                        Layout.fillWidth: true
                        Layout.fillHeight: true
                        spacing: 7

                        RowLayout {
                            Layout.fillWidth: true
                            spacing: 4

                            QQC2.Label {
                                text: root.tr("Alarmas", "Alarms")
                                font.bold: true
                                font.pixelSize: 12
                                color: root.colTextPrimary
                            }

                            Item { Layout.fillWidth: true }

                            Row {
                                spacing: 2
                                Repeater {
                                    model: [
                                        { sec: 3, label: "3s", tipEs: "Pausar a los 3 s", tipEn: "Pause after 3s" },
                                        { sec: 5, label: "5s", tipEs: "Pausar a los 5 s", tipEn: "Pause after 5s" },
                                        { sec: 10, label: "10s", tipEs: "Pausar a los 10 s", tipEn: "Pause after 10s" },
                                        { sec: 0, label: "∞", tipEs: "Sin límite (hasta pausar)", tipEn: "No limit (until paused)" }
                                    ]
                                    delegate: Rectangle {
                                        required property var modelData
                                        readonly property bool active: root.alarmAutoPauseSec === modelData.sec
                                        height: 20
                                        width: apLbl.implicitWidth + 8
                                        radius: 4
                                        color: active ? root.colHover : "transparent"
                                        border.width: active ? 1 : 0
                                        border.color: root.colTextMuted

                                        QQC2.Label {
                                            id: apLbl
                                            anchors.centerIn: parent
                                            text: modelData.label
                                            font.pixelSize: modelData.sec === 0 ? 11 : 9
                                            font.bold: active
                                            color: active ? root.colTextPrimary : root.colTextMuted
                                        }
                                        MouseArea {
                                            id: apMa
                                            anchors.fill: parent
                                            hoverEnabled: true
                                            cursorShape: Qt.PointingHandCursor
                                            onClicked: {
                                                root.alarmAutoPauseSec = modelData.sec
                                                root.apiRequest("POST", "/settings", { alarm_auto_pause_sec: modelData.sec }, function() {
                                                    root.fetchState()
                                                })
                                            }
                                        }
                                        QQC2.ToolTip.visible: apMa.containsMouse
                                        QQC2.ToolTip.text: root.lang === "en" ? modelData.tipEn : modelData.tipEs
                                    }
                                }
                            }

                            Rectangle {
                                height: 20
                                implicitWidth: volBtnLbl.implicitWidth + 10
                                radius: 4
                                color: root.volumeExpanded ? root.colHover : root.colSurfaceAlt
                                border.width: 1
                                border.color: root.colHairline

                                QQC2.Label {
                                    id: volBtnLbl
                                    anchors.centerIn: parent
                                    text: (root.soundEnabled && root.alarmVolume > 0
                                        ? ("Vol " + Math.round(root.alarmVolume * 100) + "%")
                                        : "Mute") + (root.volumeExpanded ? " ▴" : " ▾")
                                    font.pixelSize: 9
                                    color: root.colTextSecondary
                                }
                                MouseArea {
                                    anchors.fill: parent
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: root.volumeExpanded = !root.volumeExpanded
                                }
                            }

                            Rectangle {
                                height: 20
                                implicitWidth: testLbl.implicitWidth + 10
                                radius: 4
                                color: testMa.containsMouse ? root.colHover : root.colSurfaceAlt
                                border.width: 1
                                border.color: root.colHairline

                                QQC2.Label {
                                    id: testLbl
                                    anchors.centerIn: parent
                                    text: root.tr("Probar", "Test")
                                    font.pixelSize: 9
                                    color: root.colTextSecondary
                                }
                                MouseArea {
                                    id: testMa
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: {
                                        root.apiRequest("POST", "/test-alert", { symbol: root.primarySymbol }, function() {
                                            root.fetchState()
                                        })
                                    }
                                }
                            }
                        }

                        Rectangle {
                            visible: root.volumeExpanded
                            Layout.fillWidth: true
                            height: 28
                            radius: 6
                            color: root.colCanvas
                            border.width: 1
                            border.color: root.colHairline

                            RowLayout {
                                anchors.fill: parent
                                anchors.leftMargin: 8
                                anchors.rightMargin: 8
                                spacing: 6

                                QQC2.Label {
                                    text: (root.soundEnabled && root.alarmVolume > 0)
                                        ? root.tr("Silenciar", "Mute")
                                        : root.tr("Activar", "Unmute")
                                    font.pixelSize: 9
                                    color: root.colTextSecondary
                                    MouseArea {
                                        anchors.fill: parent
                                        cursorShape: Qt.PointingHandCursor
                                        onClicked: {
                                            root.apiRequest("POST", "/settings", { sound_enabled: !root.soundEnabled }, function() {
                                                root.fetchState()
                                            })
                                        }
                                    }
                                }

                                QQC2.Slider {
                                    id: volumeSlider
                                    Layout.fillWidth: true
                                    from: 0.0
                                    to: 1.0
                                    stepSize: 0.05
                                    value: root.alarmVolume
                                    onMoved: {
                                        root.alarmVolume = value
                                        root.apiRequest("POST", "/settings", {
                                            alarm_volume: Number(value.toFixed(2)),
                                            sound_enabled: value > 0
                                        }, null)
                                    }
                                }

                                QQC2.Label {
                                    text: Math.round(volumeSlider.value * 100) + "%"
                                    font.pixelSize: 9
                                    font.family: "monospace"
                                    color: root.colTextPrimary
                                    Layout.preferredWidth: 28
                                }
                            }
                        }

                        Rectangle {
                            visible: root.hasRingingAlarm && root.topAlert !== null
                            Layout.fillWidth: true
                            implicitHeight: ringRow.implicitHeight + 10
                            radius: 6
                            color: root.topAlert ? root.alertBgColor(root.topAlert.kind) : root.colBear

                            RowLayout {
                                id: ringRow
                                anchors.fill: parent
                                anchors.margins: 5
                                spacing: 6

                                QQC2.Label {
                                    Layout.fillWidth: true
                                    text: root.topAlert ? root.topAlert.title : ""
                                    font.bold: true
                                    font.pixelSize: 10
                                    color: "#FFFFFF"
                                    elide: Text.ElideRight
                                }

                                Rectangle {
                                    height: 22
                                    implicitWidth: pauseLbl.implicitWidth + 14
                                    radius: 5
                                    color: pauseMa.containsMouse ? "#FFFFFF" : "#F4F4F5"

                                    QQC2.Label {
                                        id: pauseLbl
                                        anchors.centerIn: parent
                                        text: root.tr("Pausar", "Pause")
                                        font.bold: true
                                        font.pixelSize: 10
                                        color: "#09090B"
                                    }
                                    MouseArea {
                                        id: pauseMa
                                        anchors.fill: parent
                                        hoverEnabled: true
                                        cursorShape: Qt.PointingHandCursor
                                        onClicked: {
                                            root.apiRequest("POST", "/ack", {}, function() { root.fetchState() })
                                        }
                                    }
                                }
                            }
                        }

                        RowLayout {
                            Layout.fillWidth: true
                            spacing: 5

                            Rectangle {
                                height: 26
                                implicitWidth: 36
                                radius: 5
                                color: root.formDirection === "below" ? Qt.rgba(0.94, 0.27, 0.27, 0.20) : root.colCanvas
                                border.width: 1
                                border.color: root.formDirection === "below" ? root.colBear : root.colHairline

                                QQC2.Label {
                                    anchors.centerIn: parent
                                    text: "≤"
                                    font.pixelSize: 12
                                    font.bold: true
                                    color: root.formDirection === "below" ? root.colBear : root.colTextMuted
                                }
                                MouseArea {
                                    anchors.fill: parent
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: root.formDirection = "below"
                                }
                            }

                            Rectangle {
                                height: 26
                                implicitWidth: 36
                                radius: 5
                                color: root.formDirection === "above" ? Qt.rgba(0.13, 0.77, 0.37, 0.20) : root.colCanvas
                                border.width: 1
                                border.color: root.formDirection === "above" ? root.colBull : root.colHairline

                                QQC2.Label {
                                    anchors.centerIn: parent
                                    text: "≥"
                                    font.pixelSize: 12
                                    font.bold: true
                                    color: root.formDirection === "above" ? root.colBull : root.colTextMuted
                                }
                                MouseArea {
                                    anchors.fill: parent
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: root.formDirection = "above"
                                }
                            }

                            Rectangle {
                                Layout.preferredWidth: 82
                                height: 26
                                radius: 5
                                color: root.colCanvas
                                border.width: 1
                                border.color: targetPriceInput.activeFocus ? root.colTextSecondary : root.colHairline

                                QQC2.TextField {
                                    id: targetPriceInput
                                    anchors.fill: parent
                                    anchors.leftMargin: 6
                                    anchors.rightMargin: 4
                                    background: null
                                    color: root.colTextPrimary
                                    placeholderTextColor: root.colTextMuted
                                    placeholderText: root.tr("$ Precio", "$ Price")
                                    font.pixelSize: 11
                                    font.family: "monospace"
                                    inputMethodHints: Qt.ImhFormattedNumbersOnly
                                    onAccepted: createAlarmMouse.clicked(null)
                                }
                            }

                            Rectangle {
                                Layout.fillWidth: true
                                height: 26
                                radius: 5
                                color: root.colCanvas
                                border.width: 1
                                border.color: targetNoteInput.activeFocus ? root.colTextSecondary : root.colHairline

                                QQC2.TextField {
                                    id: targetNoteInput
                                    anchors.fill: parent
                                    anchors.leftMargin: 6
                                    anchors.rightMargin: 4
                                    background: null
                                    color: root.colTextPrimary
                                    placeholderTextColor: root.colTextMuted
                                    placeholderText: root.tr("Nota", "Note")
                                    font.pixelSize: 11
                                    onAccepted: createAlarmMouse.clicked(null)
                                }
                            }

                            Rectangle {
                                height: 26
                                implicitWidth: 54
                                radius: 5
                                color: createAlarmMouse.containsMouse ? root.colTextPrimary : root.colPillActive

                                QQC2.Label {
                                    anchors.centerIn: parent
                                    text: root.tr("Crear", "Create")
                                    font.bold: true
                                    font.pixelSize: 10
                                    color: root.colPillActiveText
                                }
                                MouseArea {
                                    id: createAlarmMouse
                                    anchors.fill: parent
                                    hoverEnabled: true
                                    cursorShape: Qt.PointingHandCursor
                                    onClicked: {
                                        var raw = targetPriceInput.text.trim().replace(",", ".")
                                        var val = parseFloat(raw)
                                        if (isNaN(val) || val <= 0) {
                                            root.statusFeedback = root.tr("Precio inválido", "Invalid price")
                                            return
                                        }
                                        root.statusFeedback = ""
                                        root.apiRequest("POST", "/alerts", {
                                            symbol: root.primarySymbol,
                                            direction: root.formDirection,
                                            target_price: val,
                                            note: targetNoteInput.text.trim(),
                                            one_shot: true
                                        }, function(ok, resp) {
                                            if (ok) {
                                                targetPriceInput.text = ""
                                                targetNoteInput.text = ""
                                                root.fetchState()
                                            } else {
                                                root.statusFeedback = resp.error || "Error"
                                            }
                                        })
                                    }
                                }
                            }
                        }

                        QQC2.Label {
                            visible: root.statusFeedback !== ""
                            text: root.statusFeedback
                            color: root.colBear
                            font.pixelSize: 9
                        }

                        ListView {
                            id: alarmsListView
                            Layout.fillWidth: true
                            Layout.fillHeight: true
                            clip: true
                            model: root.filteredTargetAlerts
                            spacing: 4
                            boundsBehavior: Flickable.StopAtBounds

                            QQC2.ScrollBar.vertical: QQC2.ScrollBar {
                                policy: QQC2.ScrollBar.AsNeeded
                            }

                            QQC2.Label {
                                anchors.centerIn: parent
                                visible: alarmsListView.count === 0
                                text: root.tr("Sin alarmas en ", "No alarms for ") + root.primarySymbol
                                color: root.colTextMuted
                                font.pixelSize: 10
                            }

                            delegate: Rectangle {
                                required property var modelData
                                width: Math.max(180, alarmsListView.width - 6)
                                height: 26
                                radius: 5
                                color: modelData.triggered
                                    ? Qt.rgba(0.94, 0.27, 0.27, 0.14)
                                    : root.colCanvas
                                border.width: 1
                                border.color: modelData.triggered ? root.colBear : root.colHairline

                                RowLayout {
                                    anchors.fill: parent
                                    anchors.leftMargin: 7
                                    anchors.rightMargin: 6
                                    spacing: 5

                                    QQC2.Label {
                                        text: (modelData.direction === "above" ? "≥" : "≤")
                                            + " $" + Number(modelData.target_price).toFixed(2)
                                        font.bold: true
                                        font.pixelSize: 11
                                        font.family: "monospace"
                                        color: modelData.direction === "above" ? root.colBull : root.colBear
                                    }

                                    QQC2.Label {
                                        text: {
                                            var q = root.quotesMap[modelData.symbol]
                                            if (!q || !q.price) return ""
                                            var dist = ((Number(modelData.target_price) - Number(q.price)) / Number(q.price)) * 100
                                            return (dist >= 0 ? "+" : "") + dist.toFixed(1) + "%"
                                        }
                                        font.pixelSize: 9
                                        color: root.colTextMuted
                                    }

                                    QQC2.Label {
                                        visible: Boolean(modelData.note && modelData.note.length > 0)
                                        text: modelData.note || ""
                                        font.pixelSize: 10
                                        color: root.colTextSecondary
                                        elide: Text.ElideRight
                                        Layout.fillWidth: true
                                    }

                                    Item { Layout.fillWidth: !(modelData.note && modelData.note.length > 0) }

                                    Rectangle {
                                        visible: Boolean(modelData.triggered)
                                        height: 18
                                        implicitWidth: rearmLbl.implicitWidth + 8
                                        radius: 4
                                        color: root.colSurfaceAlt
                                        QQC2.Label {
                                            id: rearmLbl
                                            anchors.centerIn: parent
                                            text: root.tr("Rearmar", "Re-arm")
                                            font.pixelSize: 9
                                            color: root.colTextPrimary
                                        }
                                        MouseArea {
                                            anchors.fill: parent
                                            cursorShape: Qt.PointingHandCursor
                                            onClicked: {
                                                root.apiRequest("POST", "/alerts/" + modelData.id + "/rearm", {}, function() {
                                                    root.fetchState()
                                                })
                                            }
                                        }
                                    }

                                    QQC2.Label {
                                        text: "×"
                                        font.pixelSize: 12
                                        color: root.colTextMuted
                                        MouseArea {
                                            anchors.fill: parent
                                            cursorShape: Qt.PointingHandCursor
                                            onClicked: {
                                                root.apiRequest("DELETE", "/alerts/" + modelData.id, null, function() {
                                                    root.fetchState()
                                                })
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // =====================================================================
        // TOP-LEVEL OVERLAY LAYER (BLOCKS CLICK-THROUGH ABOVE NEWS & CHARTS)
        // =====================================================================
        Item {
            anchors.fill: parent
            z: 999
            visible: root.viewMenuOpen || root.langMenuOpen || (root.showSearchDropdown && root.searchResults.length > 0)

            MouseArea {
                anchors.fill: parent
                onClicked: {
                    root.viewMenuOpen = false
                    root.langMenuOpen = false
                    root.showSearchDropdown = false
                }
            }

            // Language Select Dropdown Overlay
            Rectangle {
                visible: root.langMenuOpen
                anchors.top: parent.top
                anchors.right: parent.right
                anchors.topMargin: 46
                anchors.rightMargin: 108
                width: 132
                height: langCol.implicitHeight + 12
                radius: 8
                color: root.colSurface
                border.width: 1
                border.color: root.colTextMuted

                MouseArea {
                    anchors.fill: parent
                    hoverEnabled: true
                }

                ColumnLayout {
                    id: langCol
                    anchors.fill: parent
                    anchors.margins: 6
                    spacing: 4

                    Repeater {
                        model: [
                            { id: "es", label: "Español" },
                            { id: "en", label: "English" }
                        ]
                        delegate: Rectangle {
                            required property var modelData
                            readonly property bool active: root.lang === modelData.id
                            Layout.fillWidth: true
                            height: 26
                            radius: 5
                            color: active ? root.colPillActive : (lOptMa.containsMouse ? root.colHover : "transparent")

                            QQC2.Label {
                                anchors.verticalCenter: parent.verticalCenter
                                anchors.left: parent.left
                                anchors.leftMargin: 8
                                text: modelData.label
                                font.pixelSize: 10
                                font.bold: active
                                color: active ? root.colPillActiveText : root.colTextPrimary
                            }
                            MouseArea {
                                id: lOptMa
                                anchors.fill: parent
                                hoverEnabled: true
                                cursorShape: Qt.PointingHandCursor
                                onClicked: {
                                    Plasmoid.configuration.language = modelData.id
                                    root.langMenuOpen = false
                                }
                            }
                        }
                    }
                }
            }

            // Autocomplete Dropdown Overlay
            Rectangle {
                visible: root.showSearchDropdown && root.searchResults.length > 0
                anchors.top: parent.top
                anchors.right: parent.right
                anchors.topMargin: 46
                anchors.rightMargin: 102
                width: 300
                height: Math.min(220, suggCol.implicitHeight + 10)
                radius: 8
                color: root.colSurface
                border.width: 1
                border.color: root.colTextSecondary

                MouseArea {
                    anchors.fill: parent
                    hoverEnabled: true
                }

                ColumnLayout {
                    id: suggCol
                    anchors.fill: parent
                    anchors.margins: 5
                    spacing: 2

                    Repeater {
                        model: root.searchResults

                        delegate: Rectangle {
                            required property var modelData
                            Layout.fillWidth: true
                            height: 28
                            radius: 5
                            color: suggMa.containsMouse ? root.colHover : "transparent"

                            RowLayout {
                                anchors.fill: parent
                                anchors.leftMargin: 8
                                anchors.rightMargin: 8
                                spacing: 8

                                QQC2.Label {
                                    text: modelData.symbol
                                    font.bold: true
                                    font.pixelSize: 11
                                    font.family: "monospace"
                                    color: root.colTextPrimary
                                    Layout.preferredWidth: 54
                                }
                                QQC2.Label {
                                    text: modelData.name
                                    font.pixelSize: 11
                                    color: root.colTextSecondary
                                    elide: Text.ElideRight
                                    Layout.fillWidth: true
                                }
                                QQC2.Label {
                                    text: modelData.exchange
                                    font.pixelSize: 9
                                    color: root.colTextMuted
                                }
                            }

                            MouseArea {
                                id: suggMa
                                anchors.fill: parent
                                hoverEnabled: true
                                cursorShape: Qt.PointingHandCursor
                                onClicked: {
                                    root.addTickerFromSearch(modelData.symbol, true)
                                    searchInput.text = ""
                                }
                            }
                        }
                    }
                }
            }

            // Vista / View Dropdown Overlay (Style, Theme, Sort, Language, Spike Guard)
            Rectangle {
                visible: root.viewMenuOpen
                anchors.top: parent.top
                anchors.right: parent.right
                anchors.topMargin: 46
                anchors.rightMargin: 46
                width: 276
                height: menuCol.implicitHeight + 20
                radius: 8
                color: root.colSurface
                border.width: 1
                border.color: root.colTextMuted

                MouseArea {
                    anchors.fill: parent
                    hoverEnabled: true
                }

                ColumnLayout {
                    id: menuCol
                    anchors.fill: parent
                    anchors.margins: 10
                    spacing: 9

                    // Estilo / Style
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 4
                        QQC2.Label {
                            text: root.tr("Estilo", "Style")
                            font.pixelSize: 10
                            font.bold: true
                            color: root.colTextSecondary
                        }
                        RowLayout {
                            Layout.fillWidth: true
                            spacing: 5
                            Repeater {
                                model: [
                                    { id: "mosaic", es: "Mosaico", en: "Masonry" },
                                    { id: "list", es: "Lista", en: "List" }
                                ]
                                delegate: Rectangle {
                                    required property var modelData
                                    readonly property bool active: root.newsLayout === modelData.id
                                    Layout.fillWidth: true
                                    height: 26
                                    radius: 5
                                    color: active ? root.colPillActive : root.colSurfaceAlt
                                    border.width: active ? 0 : 1
                                    border.color: root.colHairline

                                    QQC2.Label {
                                        anchors.centerIn: parent
                                        text: root.lang === "en" ? modelData.en : modelData.es
                                        font.pixelSize: 10
                                        font.bold: active
                                        color: active ? root.colPillActiveText : root.colTextPrimary
                                    }
                                    MouseArea {
                                        anchors.fill: parent
                                        cursorShape: Qt.PointingHandCursor
                                        onClicked: Plasmoid.configuration.newsLayout = modelData.id
                                    }
                                }
                            }
                        }
                    }

                    // Tema / Theme
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 4
                        QQC2.Label {
                            text: root.tr("Tema", "Theme")
                            font.pixelSize: 10
                            font.bold: true
                            color: root.colTextSecondary
                        }
                        RowLayout {
                            Layout.fillWidth: true
                            spacing: 4
                            Repeater {
                                model: [
                                    { id: "oled", es: "Negro", en: "Black" },
                                    { id: "graphite", es: "Grafito", en: "Graphite" },
                                    { id: "light", es: "Claro", en: "Light" },
                                    { id: "system", es: "Sistema", en: "System" }
                                ]
                                delegate: Rectangle {
                                    required property var modelData
                                    readonly property bool active: root.themeMode === modelData.id
                                    Layout.fillWidth: true
                                    height: 26
                                    radius: 5
                                    color: active ? root.colPillActive : root.colSurfaceAlt
                                    border.width: active ? 0 : 1
                                    border.color: root.colHairline

                                    QQC2.Label {
                                        anchors.centerIn: parent
                                        text: root.lang === "en" ? modelData.en : modelData.es
                                        font.pixelSize: 9
                                        font.bold: active
                                        color: active ? root.colPillActiveText : root.colTextPrimary
                                    }
                                    MouseArea {
                                        anchors.fill: parent
                                        cursorShape: Qt.PointingHandCursor
                                        onClicked: Plasmoid.configuration.themeMode = modelData.id
                                    }
                                }
                            }
                        }
                    }

                    // Orden / Sort
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 4
                        QQC2.Label {
                            text: root.tr("Orden", "Sort")
                            font.pixelSize: 10
                            font.bold: true
                            color: root.colTextSecondary
                        }
                        RowLayout {
                            Layout.fillWidth: true
                            spacing: 4
                            Repeater {
                                model: [
                                    { id: "relevance", es: "Relevancia", en: "Relevance" },
                                    { id: "recent", es: "Recientes", en: "Recent" },
                                    { id: "sources", es: "Medios", en: "Sources" }
                                ]
                                delegate: Rectangle {
                                    required property var modelData
                                    readonly property bool active: root.newsSort === modelData.id
                                    Layout.fillWidth: true
                                    height: 26
                                    radius: 5
                                    color: active ? root.colPillActive : root.colSurfaceAlt
                                    border.width: active ? 0 : 1
                                    border.color: root.colHairline

                                    QQC2.Label {
                                        anchors.centerIn: parent
                                        text: root.lang === "en" ? modelData.en : modelData.es
                                        font.pixelSize: 9
                                        font.bold: active
                                        color: active ? root.colPillActiveText : root.colTextPrimary
                                    }
                                    MouseArea {
                                        anchors.fill: parent
                                        cursorShape: Qt.PointingHandCursor
                                        onClicked: Plasmoid.configuration.newsSort = modelData.id
                                    }
                                }
                            }
                        }
                    }

                    // Automatic sudden-move spike alerts toggle
                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 6
                        QQC2.Label {
                            text: root.tr("Alertas automáticas por picos", "Auto spike alerts")
                            font.pixelSize: 10
                            color: root.colTextSecondary
                            Layout.fillWidth: true
                        }
                        Rectangle {
                            height: 22
                            implicitWidth: spkLbl.implicitWidth + 14
                            radius: 5
                            color: root.spikeEnabled ? root.colPillActive : root.colSurfaceAlt
                            border.width: root.spikeEnabled ? 0 : 1
                            border.color: root.colHairline

                            QQC2.Label {
                                id: spkLbl
                                anchors.centerIn: parent
                                text: root.spikeEnabled ? "ON" : "OFF"
                                font.pixelSize: 9
                                font.bold: true
                                color: root.spikeEnabled ? root.colPillActiveText : root.colTextMuted
                            }
                            MouseArea {
                                anchors.fill: parent
                                cursorShape: Qt.PointingHandCursor
                                onClicked: {
                                    var next = !root.spikeEnabled
                                    root.spikeEnabled = next
                                    root.apiRequest("POST", "/settings", { spike_enabled: next }, function() {
                                        root.fetchState()
                                    })
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
