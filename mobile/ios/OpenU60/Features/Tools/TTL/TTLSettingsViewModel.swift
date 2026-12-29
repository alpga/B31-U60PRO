import SwiftUI

@Observable
@MainActor
final class TTLSettingsViewModel {
    var status: [String: Any] = [:]
    var ttlInput = "64"
    var isLoading = false
    var isApplying = false
    var message: String?
    var messageIsError = false

    private let client: AgentClient
    private let authManager: AuthManager

    init(client: AgentClient, authManager: AuthManager) {
        self.client = client
        self.authManager = authManager
    }

    var active: Bool { JSONValue.bool(status["active"]) }
    var ipv6Active: Bool { JSONValue.bool(status["ipv6_active"]) }
    var ttlValue: Int { JSONValue.int(status["ttl_value"]) }

    func refresh() async {
        isLoading = true
        do {
            status = try await client.getJSON("/api/ttl/status")
            let current = JSONValue.int(status["ttl_value"])
            if current > 0 { ttlInput = "\(current)" }
        } catch {
            showMessage("加载失败：\(error.localizedDescription)", isError: true)
        }
        isLoading = false
    }

    func apply() async {
        guard let ttl = Int(ttlInput.trimmingCharacters(in: .whitespaces)), (1...255).contains(ttl) else {
            showMessage("TTL 必须是 1-255 的整数", isError: true)
            return
        }
        isApplying = true
        do {
            let data = try await client.putJSON("/api/ttl/set", body: ["ttl": ttl])
            let v4 = data["ipv4"] as? Bool ?? false
            let v6 = data["ipv6"] as? Bool ?? false
            showMessage("TTL 已设为 \(ttl)（IPv4: \(v4 ? "成功" : "失败")，IPv6: \(v6 ? "成功" : "失败")）", isError: !(v4 || v6))
            await refresh()
        } catch {
            showMessage("设置失败：\(error.localizedDescription)", isError: true)
        }
        isApplying = false
    }

    func clear() async {
        isApplying = true
        do {
            _ = try await client.deleteJSON("/api/ttl/clear")
            showMessage("已清除 TTL/HL 规则", isError: false)
            await refresh()
        } catch {
            showMessage("清除失败：\(error.localizedDescription)", isError: true)
        }
        isApplying = false
    }

    private func showMessage(_ text: String, isError: Bool) {
        message = text
        messageIsError = isError
    }
}
