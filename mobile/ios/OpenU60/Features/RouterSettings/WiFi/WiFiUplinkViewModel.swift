import SwiftUI

@Observable
@MainActor
final class WiFiUplinkViewModel {
    var data: [String: Any] = [:]
    var scanResults: [[String: Any]] = []
    var isLoading = false
    var isScanning = false
    var isSaving = false
    var message: String?
    var messageIsError = false

    var showAddSheet = false
    var addSSID = ""
    var addSecurity = "wpa2"
    var addPassword = ""
    var addHidden = false

    private let client: AgentClient
    private let authManager: AuthManager

    init(client: AgentClient, authManager: AuthManager) {
        self.client = client
        self.authManager = authManager
    }

    var revision: Int { JSONValue.int(data["revision"]) }
    var enabled: Bool { JSONValue.bool(data["enabled"]) }
    var state: String { JSONValue.string(data["state"]) }
    var reason: String { JSONValue.string(data["reason"]) }
    var networks: [[String: Any]] { JSONValue.dictArray(data["networks"]) }
    var maxNetworks: Int { JSONValue.int(data["max_networks"]) }
    var loginRemaining: Double { JSONValue.double(data["login_remaining"]) }
    var online: Bool { JSONValue.bool(data["online"]) }

    var stateLabel: String {
        switch state {
        case "off": return "已关闭"
        case "unavailable": return "不可用"
        case "connecting": return "连接中"
        case "obtaining_ip": return "获取 IP 地址"
        case "checking": return "检测网络连通性"
        case "online": return "在线"
        case "no_internet": return "已连接，但无法访问互联网"
        case "needs_login": return "需要网页登录"
        case "logging_in": return "登录模式"
        default: return state.isEmpty ? "未知" : state
        }
    }

    var stateColor: Color {
        switch state {
        case "online": return .green
        case "needs_login", "no_internet", "logging_in": return .orange
        case "connecting", "obtaining_ip", "checking": return .blue
        default: return .secondary
        }
    }

    func refresh() async {
        isLoading = true
        do {
            data = try await client.getJSON("/api/wifi/uplink")
        } catch {
            showMessage("加载失败：\(error.localizedDescription)", isError: true)
        }
        isLoading = false
    }

    func setEnabled(_ on: Bool) async {
        await update(["expected_revision": revision, "enabled": on], success: on ? "已启用 Wi-Fi 中继" : "已关闭 Wi-Fi 中继")
    }

    func scan() async {
        isScanning = true
        message = nil
        do {
            let result = try await client.postJSON("/api/wifi/uplink/scan")
            scanResults = JSONValue.dictArray(result["networks"])
            if scanResults.isEmpty {
                showMessage("未扫描到可用网络", isError: false)
            }
        } catch {
            showMessage("扫描失败：\(error.localizedDescription)", isError: true)
        }
        isScanning = false
    }

    func prepareAdd(ssid: String, security: String) {
        addSSID = ssid
        addSecurity = Self.normalizeSecurity(security)
        addPassword = ""
        addHidden = false
        showAddSheet = true
    }

    func addNetwork() async {
        let ssid = addSSID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !ssid.isEmpty else {
            showMessage("请输入网络名称 (SSID)", isError: true)
            return
        }
        if addSecurity != "open" && addPassword.isEmpty {
            showMessage("请输入 Wi-Fi 密码", isError: true)
            return
        }
        guard networks.count < maxNetworks else {
            showMessage("最多保存 \(maxNetworks) 个网络", isError: true)
            return
        }
        var list: [[String: Any]] = networks.map { existing in
            [
                "id": JSONValue.int(existing["id"]),
                "ssid": JSONValue.string(existing["ssid"]),
                "security": JSONValue.string(existing["security"]),
                "hidden": JSONValue.bool(existing["hidden"]),
            ]
        }
        list.append([
            "ssid": ssid,
            "security": addSecurity,
            "password": addPassword,
            "hidden": addHidden,
        ])
        let ok = await update(["expected_revision": revision, "networks": list], success: "已添加 \(ssid)")
        if ok {
            showAddSheet = false
            addSSID = ""
            addPassword = ""
            addHidden = false
        }
    }

    func removeNetwork(_ network: [String: Any]) async {
        let id = JSONValue.int(network["id"])
        let list: [[String: Any]] = networks
            .filter { JSONValue.int($0["id"]) != id }
            .map { existing in
                [
                    "id": JSONValue.int(existing["id"]),
                    "ssid": JSONValue.string(existing["ssid"]),
                    "security": JSONValue.string(existing["security"]),
                    "hidden": JSONValue.bool(existing["hidden"]),
                ]
            }
        await update(["expected_revision": revision, "networks": list], success: "已删除 \(JSONValue.string(network["ssid"]))")
    }

    func setLogin(_ on: Bool) async {
        isSaving = true
        do {
            data = try await client.postJSON("/api/wifi/uplink/login", body: ["enabled": on])
            showMessage(on ? "登录模式已开启（10 分钟）" : "登录模式已关闭", isError: false)
        } catch {
            showMessage("失败：\(error.localizedDescription)", isError: true)
        }
        isSaving = false
    }

    @discardableResult
    private func update(_ body: [String: Any], success: String) async -> Bool {
        isSaving = true
        do {
            data = try await client.putJSON("/api/wifi/uplink", body: body)
            showMessage(success, isError: false)
            isSaving = false
            return true
        } catch {
            showMessage("保存失败：\(error.localizedDescription)", isError: true)
            isSaving = false
            return false
        }
    }

    private func showMessage(_ text: String, isError: Bool) {
        message = text
        messageIsError = isError
    }

    static func normalizeSecurity(_ raw: String) -> String {
        switch raw {
        case "wpa2", "wpa3", "wpa2_wpa3", "open": return raw
        default: return "wpa2"
        }
    }

    static func securityLabel(_ raw: String) -> String {
        switch raw {
        case "open": return "开放"
        case "wpa2": return "WPA2"
        case "wpa3": return "WPA3"
        case "wpa2_wpa3": return "WPA2/WPA3"
        default: return raw
        }
    }
}
