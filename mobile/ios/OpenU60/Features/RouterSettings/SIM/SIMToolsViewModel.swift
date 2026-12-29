import SwiftUI

@Observable
@MainActor
final class SIMToolsViewModel {
    var slots: [[String: Any]] = []
    var efDir: [String: Any] = [:]
    var envelopeInput = ""
    var envelopeStatus = ""
    var envelopeResponse = ""
    var profileID = "68"
    var profileResult = ""
    var isLoading = false
    var isSending = false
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
            async let slotsData = client.getJSON("/api/sim/slots")
            async let dirData = client.getJSON("/api/sim/ef-dir")
            let (slotsResult, dirResult) = try await (slotsData, dirData)
            slots = JSONValue.dictArray(slotsResult["slots"])
            efDir = dirResult
        } catch {
            showMessage("加载失败：\(error.localizedDescription)", isError: true)
        }
        isLoading = false
    }

    func sendProfile() async {
        guard let id = Int(profileID.trimmingCharacters(in: .whitespaces)), (60...120).contains(id) else {
            showMessage("请求号必须是 60-120 的整数", isError: true)
            return
        }
        isSending = true
        message = nil
        profileResult = ""
        do {
            let data = try await client.postJSON("/api/stk/profile", body: ["id": id])
            let reason = JSONValue.string(data["reason"])
            profileResult = reason.isEmpty ? "已发送终端能力配置（请求号 \(id)）" : reason
        } catch {
            showMessage("发送失败：\(error.localizedDescription)", isError: true)
        }
        isSending = false
    }

    func sendEnvelope() async {
        let hex = envelopeInput
            .replacingOccurrences(of: " ", with: "")
            .replacingOccurrences(of: "\n", with: "")
            .uppercased()
        guard !hex.isEmpty else {
            showMessage("请输入十六进制数据", isError: true)
            return
        }
        guard hex.count % 2 == 0, hex.allSatisfy({ $0.isHexDigit }) else {
            showMessage("请输入合法的十六进制数据（偶数位）", isError: true)
            return
        }
        isSending = true
        message = nil
        envelopeStatus = ""
        envelopeResponse = ""
        do {
            let data = try await client.postJSON("/api/sim/envelope", body: ["data": hex])
            envelopeStatus = JSONValue.string(data["status"])
            envelopeResponse = JSONValue.string(data["response"])
        } catch {
            showMessage("发送失败：\(error.localizedDescription)", isError: true)
        }
        isSending = false
    }

    private func showMessage(_ text: String, isError: Bool) {
        message = text
        messageIsError = isError
    }
}
