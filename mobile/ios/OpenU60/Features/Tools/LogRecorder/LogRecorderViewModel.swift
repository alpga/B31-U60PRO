import SwiftUI

enum LogKind: String, CaseIterable, Identifiable {
    case signal
    case connection

    var id: String { rawValue }

    var title: String {
        switch self {
        case .signal: return "信号日志"
        case .connection: return "连接日志"
        }
    }

    var countKey: String {
        switch self {
        case .signal: return "samples"
        case .connection: return "events"
        }
    }
}

@Observable
@MainActor
final class LogRecorderViewModel {
    var kind: LogKind = .signal
    var status: [String: Any] = [:]
    var isLoading = false
    var isBusy = false
    var message: String?
    var messageIsError = false

    var durationSecs = 3600
    var intervalSecs = 3
    var downloadedURL: URL?
    var downloadedKind: LogKind = .signal

    private let client: AgentClient
    private let authManager: AuthManager

    init(client: AgentClient, authManager: AuthManager) {
        self.client = client
        self.authManager = authManager
    }

    var running: Bool { JSONValue.bool(status["running"]) }
    var count: Int { JSONValue.int(status[kind.countKey]) }
    var elapsedSecs: Double { JSONValue.double(status["elapsed_secs"]) }
    var duration: Double { JSONValue.double(status["duration_secs"]) }
    var interval: Int { JSONValue.int(status["interval_secs"]) }
    var lastError: String { JSONValue.string(status["last_error"]) }
    var maxBytes: Double { JSONValue.double(status["max_bytes"]) }

    func refresh() async {
        isLoading = true
        do {
            status = try await client.getJSON("/api/logger/\(kind.rawValue)/status")
        } catch {
            showMessage("加载失败：\(error.localizedDescription)", isError: true)
        }
        isLoading = false
    }

    func select(_ newKind: LogKind) async {
        guard newKind != kind else { return }
        kind = newKind
        status = [:]
        await refresh()
    }

    func start() async {
        isBusy = true
        do {
            _ = try await client.postJSON("/api/logger/\(kind.rawValue)/start", body: [
                "duration_secs": durationSecs,
                "interval_secs": intervalSecs,
            ])
            showMessage("已开始记录\(kind.title)", isError: false)
            await refresh()
        } catch {
            showMessage("启动失败：\(error.localizedDescription)", isError: true)
        }
        isBusy = false
    }

    func stop() async {
        isBusy = true
        do {
            _ = try await client.postJSON("/api/logger/\(kind.rawValue)/stop")
            showMessage("已停止记录", isError: false)
            await refresh()
        } catch {
            showMessage("停止失败：\(error.localizedDescription)", isError: true)
        }
        isBusy = false
    }

    func download() async {
        isBusy = true
        do {
            let url = try await client.downloadFile("/api/logger/\(kind.rawValue)/download")
            let attributes = try? FileManager.default.attributesOfItem(atPath: url.path)
            let size = (attributes?[.size] as? NSNumber)?.intValue ?? 0
            downloadedKind = kind
            downloadedURL = url
            showMessage("已下载 \(ByteFormatter.human(Double(size))) 的 \(kind.title)", isError: false)
        } catch {
            showMessage("下载失败：\(error.localizedDescription)", isError: true)
        }
        isBusy = false
    }

    private func showMessage(_ text: String, isError: Bool) {
        message = text
        messageIsError = isError
    }
}
