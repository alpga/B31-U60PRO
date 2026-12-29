import SwiftUI

@Observable
@MainActor
final class SystemTimeViewModel {
    var status: [String: Any] = [:]
    var zones: [[String: Any]] = []
    var isLoading = false
    var isSaving = false
    var message: String?
    var messageIsError = false

    var tzMode = "auto"
    var selectedZone = ""
    var manualDate = Date()

    private let client: AgentClient
    private let authManager: AuthManager

    init(client: AgentClient, authManager: AuthManager) {
        self.client = client
        self.authManager = authManager
    }

    var timeAuto: Bool { JSONValue.bool(status["time_auto"]) }
    var zone: String { JSONValue.string(status["zone"]) }
    var offsetLabel: String { JSONValue.string(status["offset_label"]) }
    var source: String { JSONValue.string(status["source"]) }
    var localTime: String { JSONValue.string(status["local"]) }
    var utcTime: String { JSONValue.string(status["utc"]) }
    var ntpServer: String { JSONValue.string(status["ntp_server"]) }
    var timeMode: String { JSONValue.string(status["time_mode"]) }
    var lastSync: Double { JSONValue.double(status["last_sync"]) }
    var lastSyncError: String { JSONValue.string(status["last_sync_error"]) }
    var lastSyncServer: String { JSONValue.string(status["last_sync_server"]) }

    func refresh() async {
        isLoading = true
        do {
            async let timeData = client.getJSON("/api/system/time")
            async let zoneData = client.getJSON("/api/system/timezones")
            let (time, zoneResult) = try await (timeData, zoneData)
            status = time
            zones = JSONValue.dictArray(zoneResult["zones"])
            tzMode = JSONValue.string(status["tz_mode"]).isEmpty ? "auto" : JSONValue.string(status["tz_mode"])
            selectedZone = zone.isEmpty ? JSONValue.string(status["manual_zone"]) : zone
        } catch {
            showMessage("加载失败：\(error.localizedDescription)", isError: true)
        }
        isLoading = false
    }

    func setTimeAuto(_ on: Bool) async {
        await put(["time_auto": on], success: on ? "已开启自动对时" : "已关闭自动对时")
    }

    func setZoneMode(_ mode: String, zone name: String) async {
        var body: [String: Any] = ["tz_mode": mode]
        if mode == "manual" {
            guard !name.isEmpty else {
                showMessage("请选择时区", isError: true)
                return
            }
            body["zone"] = name
        }
        await put(body, success: mode == "manual" ? "时区已设为 \(name)" : "时区已设为自动")
    }

    func syncNow() async {
        await put(["sync_now": true], success: "已请求立即同步时间")
    }

    func applyManualTime() async {
        let parts = Calendar.current.dateComponents([.year, .month, .day, .hour, .minute, .second], from: manualDate)
        let body: [String: Any] = [
            "set_local": [
                "year": parts.year ?? 2026,
                "month": parts.month ?? 1,
                "day": parts.day ?? 1,
                "hour": parts.hour ?? 0,
                "minute": parts.minute ?? 0,
                "second": parts.second ?? 0,
            ],
        ]
        await put(body, success: "设备时间已更新")
    }

    private func put(_ body: [String: Any], success: String) async {
        isSaving = true
        do {
            let data = try await client.putJSON("/api/system/time", body: body)
            if !data.isEmpty {
                status = data
                tzMode = JSONValue.string(status["tz_mode"]).isEmpty ? tzMode : JSONValue.string(status["tz_mode"])
                selectedZone = JSONValue.string(status["zone"]).isEmpty ? selectedZone : JSONValue.string(status["zone"])
            }
            showMessage(success, isError: false)
        } catch {
            showMessage("失败：\(error.localizedDescription)", isError: true)
        }
        isSaving = false
    }

    private func showMessage(_ text: String, isError: Bool) {
        message = text
        messageIsError = isError
    }
}
