import SwiftUI

@Observable
@MainActor
final class AlertsViewModel {
    var items: [[String: Any]] = []
    var unackedCount = 0
    var isLoading = false
    var message: String?
    var messageIsError = false

    private let client: AgentClient
    private let authManager: AuthManager

    init(client: AgentClient, authManager: AuthManager) {
        self.client = client
        self.authManager = authManager
    }

    func refresh() async {
        isLoading = true
        do {
            let data = try await client.getJSON("/api/alerts")
            items = JSONValue.dictArray(data["items"])
            unackedCount = JSONValue.int(data["unacked"])
        } catch {
            showMessage("加载失败：\(error.localizedDescription)", isError: true)
        }
        isLoading = false
    }

    func ack(_ item: [String: Any]) async {
        let id = JSONValue.int(item["id"])
        guard id > 0 else { return }
        await postAck(["ids": [id]], success: "已标记为已读")
    }

    func ackAll() async {
        await postAck([:], success: "已全部标记为已读")
    }

    func clearAcked() async {
        isLoading = true
        do {
            _ = try await client.deleteJSON("/api/alerts")
            showMessage("已清除已读通知", isError: false)
            await refresh()
        } catch {
            showMessage("清除失败：\(error.localizedDescription)", isError: true)
        }
        isLoading = false
    }

    private func postAck(_ body: [String: Any], success: String) async {
        isLoading = true
        do {
            _ = try await client.postJSON("/api/alerts/ack", body: body)
            showMessage(success, isError: false)
            await refresh()
        } catch {
            showMessage("操作失败：\(error.localizedDescription)", isError: true)
        }
        isLoading = false
    }

    private func showMessage(_ text: String, isError: Bool) {
        message = text
        messageIsError = isError
    }
}

/// Visual mapping for the alert levels the agent emits (`info` | `warn` | `error`).
enum AlertLevelStyle {
    static func color(_ level: String) -> Color {
        switch level {
        case "error": return .red
        case "warn": return .orange
        default: return .blue
        }
    }

    static func icon(_ level: String) -> String {
        switch level {
        case "error": return "exclamationmark.octagon.fill"
        case "warn": return "exclamationmark.triangle.fill"
        default: return "info.circle.fill"
        }
    }
}
