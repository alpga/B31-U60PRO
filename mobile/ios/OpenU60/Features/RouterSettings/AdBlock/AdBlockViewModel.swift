import SwiftUI

@Observable
@MainActor
final class AdBlockViewModel {
    var status: [String: Any] = [:]
    var isLoading = false
    var message: String?
    var messageIsError = false
    var newAllowDomain = ""

    private let client: AgentClient
    private let authManager: AuthManager

    init(client: AgentClient, authManager: AuthManager) {
        self.client = client
        self.authManager = authManager
    }

    var enabled: Bool { JSONValue.bool(status["enabled"]) }
    var active: Bool { JSONValue.bool(status["active"]) }
    var pausedUntil: Double { JSONValue.double(status["paused_until"]) }
    var allowList: [String] { JSONValue.stringArray(status["allow"]) }
    var list: [String: Any] { JSONValue.dict(status["list"]) }
    var stats: [String: Any] { JSONValue.dict(status["stats"]) }
    var lastError: String { JSONValue.string(status["last_error"]) }

    var isPaused: Bool { pausedUntil > Date().timeIntervalSince1970 }

    func refresh() async {
        isLoading = true
        do {
            status = try await client.getJSON("/api/adblock/status")
        } catch {
            showMessage("加载失败：\(error.localizedDescription)", isError: true)
        }
        isLoading = false
    }

    func setEnabled(_ on: Bool) async {
        isLoading = true
        do {
            let data = try await client.putJSON("/api/adblock/config", body: ["enabled": on])
            if !data.isEmpty { status = data }
            showMessage(on ? "广告拦截已启用" : "广告拦截已停用", isError: false)
        } catch {
            showMessage("失败：\(error.localizedDescription)", isError: true)
        }
        isLoading = false
    }

    func pause(minutes: Int) async {
        isLoading = true
        do {
            let data = try await client.postJSON("/api/adblock/pause", body: ["minutes": minutes])
            if !data.isEmpty { status = data }
            showMessage("已暂停 \(minutes) 分钟", isError: false)
        } catch {
            showMessage("失败：\(error.localizedDescription)", isError: true)
        }
        isLoading = false
    }

    func resume() async {
        isLoading = true
        do {
            let data = try await client.postJSON("/api/adblock/resume")
            if !data.isEmpty { status = data }
            showMessage("已恢复拦截", isError: false)
        } catch {
            showMessage("失败：\(error.localizedDescription)", isError: true)
        }
        isLoading = false
    }

    func updateList() async {
        isLoading = true
        do {
            _ = try await client.postJSON("/api/adblock/update")
            showMessage("正在后台更新拦截列表", isError: false)
        } catch {
            showMessage("失败：\(error.localizedDescription)", isError: true)
        }
        isLoading = false
    }

    func addAllowDomain() async {
        let domain = newAllowDomain.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !domain.isEmpty else {
            showMessage("请输入域名", isError: true)
            return
        }
        guard !allowList.contains(domain) else {
            showMessage("该域名已在白名单中", isError: true)
            return
        }
        await saveAllowList(allowList + [domain], success: "已添加白名单 \(domain)")
        newAllowDomain = ""
    }

    func removeAllowDomain(_ domain: String) async {
        await saveAllowList(allowList.filter { $0 != domain }, success: "已移除 \(domain)")
    }

    private func saveAllowList(_ list: [String], success: String) async {
        isLoading = true
        do {
            let data = try await client.putJSON("/api/adblock/config", body: ["allow": list])
            if !data.isEmpty { status = data }
            showMessage(success, isError: false)
        } catch {
            showMessage("失败：\(error.localizedDescription)", isError: true)
        }
        isLoading = false
    }

    private func showMessage(_ text: String, isError: Bool) {
        message = text
        messageIsError = isError
    }
}
