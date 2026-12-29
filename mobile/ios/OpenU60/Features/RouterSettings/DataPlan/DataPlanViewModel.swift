import SwiftUI

@Observable
@MainActor
final class DataPlanViewModel {
    var plan: [String: Any] = [:]
    var usage: [String: Any] = [:]
    var isLoading = false
    var isSaving = false
    var message: String?
    var messageIsError = false

    var enabled = false
    var quotaGB = ""
    var alertPercent = 80
    var resetDay = 1

    private let client: AgentClient
    private let authManager: AuthManager

    init(client: AgentClient, authManager: AuthManager) {
        self.client = client
        self.authManager = authManager
    }

    var quotaBytes: Double { JSONValue.double(plan["quota_bytes"]) }
    var cycleBytes: Double { JSONValue.double(usage["cycle_bytes"]) }
    var todayBytes: Double { JSONValue.double(usage["today_bytes"]) }
    var percent: Double { JSONValue.double(usage["percent"]) }
    var daysLeft: Int { JSONValue.int(usage["days_left"]) }

    func refresh() async {
        isLoading = true
        do {
            let data = try await client.getJSON("/api/data-plan")
            plan = JSONValue.dict(data["plan"])
            usage = JSONValue.dict(data["usage"])
            enabled = JSONValue.bool(plan["enabled"])
            let bytes = JSONValue.double(plan["quota_bytes"])
            if bytes > 0 {
                let gb = bytes / 1_073_741_824.0
                quotaGB = gb == gb.rounded() ? String(format: "%.0f", gb) : String(format: "%.2f", gb)
            } else {
                quotaGB = ""
            }
            alertPercent = JSONValue.int(plan["alert_percent"])
            resetDay = max(1, min(28, JSONValue.int(plan["reset_day"])))
        } catch {
            showMessage("加载失败：\(error.localizedDescription)", isError: true)
        }
        isLoading = false
    }

    func save() async {
        let trimmed = quotaGB.trimmingCharacters(in: .whitespaces)
        var gb: Double = 0
        if !trimmed.isEmpty {
            guard let parsed = Double(trimmed), parsed.isFinite, parsed >= 0 else {
                showMessage("套餐额度必须是大于等于 0 的数字", isError: true)
                return
            }
            gb = parsed
        }
        isSaving = true
        do {
            let data = try await client.putJSON("/api/data-plan", body: [
                "enabled": enabled,
                "quota_gb": gb,
                "alert_percent": max(0, min(100, alertPercent)),
                "reset_day": max(1, min(28, resetDay)),
            ])
            plan = JSONValue.dict(data["plan"])
            usage = JSONValue.dict(data["usage"])
            showMessage("流量套餐已保存", isError: false)
        } catch {
            showMessage("保存失败：\(error.localizedDescription)", isError: true)
        }
        isSaving = false
    }

    private func showMessage(_ text: String, isError: Bool) {
        message = text
        messageIsError = isError
    }
}
