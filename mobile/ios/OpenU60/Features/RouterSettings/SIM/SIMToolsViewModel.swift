import SwiftUI

@Observable
@MainActor
final class SIMToolsViewModel {
    var slots: [[String: Any]] = []
    var efDir: [String: Any] = [:]
    var envelopeInput = ""
    var envelopeStatus = ""
    var envelopeResponse = ""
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
