import SwiftUI

@Observable
@MainActor
final class MaintenanceViewModel {
    var version: [String: Any] = [:]
    var usage = "data"
    var voiceDomain = ""
    var freedKB: Int?
    var isLoading = false
    var isBusy = false
    var message: String?
    var messageIsError = false

    var showRestartConfirm = false
    var showShutdownConfirm = false

    private let client: AgentClient
    private let authManager: AuthManager

    init(client: AgentClient, authManager: AuthManager) {
        self.client = client
        self.authManager = authManager
    }

    var agentVersion: String { JSONValue.string(version["agent"]) }
    var apiVersion: Int { JSONValue.int(version["api"]) }

    func refresh() async {
        isLoading = true
        do {
            version = try await client.getJSON("/api/version")
        } catch {
            showMessage("加载失败：\(error.localizedDescription)", isError: true)
        }
        isLoading = false
    }

    func applyUsage() async {
        isBusy = true
        do {
            var body: [String: Any] = ["usage": usage]
            if !voiceDomain.isEmpty { body["voice_domain"] = voiceDomain }
            let data = try await client.postJSON("/api/modem/usage", body: body)
            let applied = JSONValue.bool(data["applied"])
            showMessage(applied ? "网络偏好已设为 \(usage == "data" ? "数据优先" : "语音优先")" : "设置未生效", isError: !applied)
        } catch {
            showMessage("设置失败：\(error.localizedDescription)", isError: true)
        }
        isBusy = false
    }

    func dropCaches() async {
        isBusy = true
        do {
            let data = try await client.postJSON("/api/system/drop-caches")
            freedKB = JSONValue.int(data["freed_kb"])
            showMessage("缓存已清理，释放约 \(freedKB ?? 0) KB 内存", isError: false)
        } catch {
            showMessage("清理失败：\(error.localizedDescription)", isError: true)
        }
        isBusy = false
    }

    func restartAgent() async {
        isBusy = true
        do {
            let data = try await client.postJSON("/api/system/restart-agent")
            showMessage(JSONValue.string(data["message"]).isEmpty ? "Agent 正在重启" : JSONValue.string(data["message"]), isError: false)
        } catch {
            showMessage("重启失败：\(error.localizedDescription)", isError: true)
        }
        isBusy = false
    }

    func shutdownDevice() async {
        isBusy = true
        do {
            _ = try await client.postJSON("/api/device/shutdown")
            showMessage("已发送关机指令，设备即将断电", isError: false)
        } catch {
            showMessage("关机失败：\(error.localizedDescription)", isError: true)
        }
        isBusy = false
    }

    private func showMessage(_ text: String, isError: Bool) {
        message = text
        messageIsError = isError
    }
}
