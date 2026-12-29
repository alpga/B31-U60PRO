import Foundation

/// REST client for the zte-agent HTTP API.
///
/// `baseURL` and `token` stay main-actor state because Settings observes them, but the transport
/// and the JSON parse run off the main actor: one dashboard tick decodes sixteen payloads, the
/// largest of which has a hundred-plus keys.
@Observable
@MainActor
final class AgentClient {
    var baseURL: String
    /// One dashboard read serves every compatibility slice in a poll tick.
    private let sources = SourceSnapshot()
    var token: String?

    /// Invoked when a request comes back 401. Returning `true` means a fresh session was
    /// established, and the request is replayed exactly once. `AuthManager` installs this so
    /// call sites never have to implement session recovery themselves.
    @ObservationIgnored
    var onUnauthorized: (@MainActor () async -> Bool)?

    /// Moves each time a response shows the router on another SIM identity or in another
    /// switch phase (see `SimIdentityTracker`). Screens re-read SIM-bound state when it does.
    private(set) var identityRevision = 0
    @ObservationIgnored private var identity = SimIdentityTracker()

    private let session: URLSession

    init(baseURL: String = "http://192.168.0.1:9090") {
        let config = URLSessionConfiguration.default
        config.timeoutIntervalForRequest = 10
        config.timeoutIntervalForResource = 15
        // Every response is live device state polled on a timer: it must not be served from a
        // cache, nor written to the shared on-disk one. The interface is deliberately left to the
        // routing table — the configured host is whatever the user typed, and pinning the session
        // to Wi-Fi would fail every request as "Cannot reach the agent" with no way to relax it.
        config.requestCachePolicy = .reloadIgnoringLocalCacheData
        config.urlCache = nil
        self.session = URLSession(configuration: config)
        self.baseURL = baseURL
    }

    // MARK: - Typed REST methods

    func get<T: Decodable>(_ path: String) async throws -> T {
        try await send(method: "GET", path: path, body: nil) { try AgentClient.decodeEnvelope($0) }
    }

    func post<T: Decodable>(_ path: String, body: (any Encodable)? = nil) async throws -> T {
        let bodyData = try encodeBody(body)
        return try await send(method: "POST", path: path, body: bodyData) { try AgentClient.decodeEnvelope($0) }
    }

    func put<T: Decodable>(_ path: String, body: (any Encodable)? = nil) async throws -> T {
        let bodyData = try encodeBody(body)
        return try await send(method: "PUT", path: path, body: bodyData) { try AgentClient.decodeEnvelope($0) }
    }

    // MARK: - Raw JSON

    /// GET a path and return the `data` field as a raw dictionary.
    /// Useful for endpoints where the response format matches `[String: Any]` parsers.
    ///
    /// Pass `retryOnUnauthorized: false` when the host on the other end is not known to be the
    /// agent — a discovery probe, say. A 401 then surfaces as `AgentError.unauthorized` without
    /// waking the session-recovery hook, which would otherwise offer the router password to
    /// whatever happens to be listening on that address.
    func getJSON(_ path: String, retryOnUnauthorized: Bool = true) async throws -> [String: Any] {
        let payload = try await envelopeData(
            method: "GET",
            path: path,
            body: nil,
            retryOnUnauthorized: retryOnUnauthorized
        )
        return payload as? [String: Any] ?? [:]
    }

    /// GET a path and return the `data` field as an array of dictionaries.
    func getJSONArray(_ path: String) async throws -> [[String: Any]] {
        let payload = try await envelopeData(method: "GET", path: path, body: nil)
        return payload as? [[String: Any]] ?? []
    }

    /// POST with a raw dict body and return the `data` field as a raw dictionary.
    func postJSON(_ path: String, body: [String: Any] = [:]) async throws -> [String: Any] {
        let bodyData = try JSONSerialization.data(withJSONObject: body)
        let payload = try await envelopeData(method: "POST", path: path, body: bodyData)
        return payload as? [String: Any] ?? [:]
    }

    /// PUT with a raw dict body and return the `data` field as a raw dictionary.
    func putJSON(_ path: String, body: [String: Any] = [:]) async throws -> [String: Any] {
        let bodyData = try JSONSerialization.data(withJSONObject: body)
        let payload = try await envelopeData(method: "PUT", path: path, body: bodyData)
        return payload as? [String: Any] ?? [:]
    }

    /// DELETE with a raw dict body and return the `data` field as a raw dictionary.
    func deleteJSON(_ path: String, body: [String: Any] = [:]) async throws -> [String: Any] {
        let bodyData = try JSONSerialization.data(withJSONObject: body)
        let payload = try await envelopeData(method: "DELETE", path: path, body: bodyData)
        return payload as? [String: Any] ?? [:]
    }

    // MARK: - SIM identity

    /// Keeps `identityRevision` current on a screen that polls nothing stamped itself: the
    /// dashboard's poller stops while another tab is shown. `/api/esim/switch` is answered from
    /// the agent's memory, so this costs the router no ubus fork.
    func watchSimIdentity() async {
        while !Task.isCancelled {
            _ = try? await getJSON("/api/esim/switch")
            try? await Task.sleep(for: .seconds(2))
        }
    }

    // MARK: - Auth

    /// Login with plaintext password. Returns the token string.
    @discardableResult
    func login(password: String) async throws -> String {
        let bodyData = try JSONEncoder().encode(["password": password])
        // `authenticated: false` also keeps this request out of the 401 retry hook, which would
        // otherwise be able to call back into login and recurse.
        let receivedToken = try await send(
            method: "POST",
            path: "/api/auth/login",
            body: bodyData,
            authenticated: false
        ) { data -> String in
            guard let json = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                throw AgentError.decodingError("登录响应不是 JSON 对象")
            }
            guard let ok = json["ok"] as? Bool, ok,
                  let dataDict = json["data"] as? [String: Any],
                  let issued = dataDict["token"] as? String, !issued.isEmpty else {
                throw AgentError.unauthorized
            }
            return issued
        }

        token = receivedToken
        return receivedToken
    }

    /// Check if the agent is reachable. Any HTTP response counts as reachable.
    func ping() async -> Bool {
        guard let url = URL(string: baseURL) else { return false }
        var req = URLRequest(url: url)
        req.httpMethod = "HEAD"
        req.timeoutInterval = 3
        do {
            let (_, response) = try await session.data(for: req)
            return response is HTTPURLResponse
        } catch {
            return false
        }
    }

    /// GET a raw file response (e.g. the CSV log download) and write it to a temporary file.
    /// The caller shares or reads the returned URL; the file lives in the app's temporary directory.
    func downloadFile(_ path: String) async throws -> URL {
        let request = try makeRequest(method: "GET", path: path, body: nil, authenticated: true)
        do {
            return try await downloadFileData(request, path: path)
        } catch let error as AgentError where error.isUnauthorized {
            guard let onUnauthorized, await onUnauthorized() else { throw error }
            let retry = try makeRequest(method: "GET", path: path, body: nil, authenticated: true)
            return try await downloadFileData(retry, path: path)
        }
    }

    private func downloadFileData(_ request: URLRequest, path: String) async throws -> URL {
        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await session.data(for: request)
        } catch let error as URLError {
            throw AgentClient.translate(error)
        } catch {
            throw AgentError.networkError(error)
        }
        guard let http = response as? HTTPURLResponse else { throw AgentError.serverUnreachable }
        guard (200...299).contains(http.statusCode) else {
            if http.statusCode == 401 { throw AgentError.unauthorized }
            let message = String(data: data, encoding: .utf8) ?? "HTTP 状态码 \(http.statusCode)"
            throw AgentError.serverError(message)
        }
        let name = path.split(separator: "/").last.map(String.init) ?? "download.csv"
        let url = FileManager.default.temporaryDirectory
            .appendingPathComponent("u60-\(UUID().uuidString.prefix(8))-\(name)")
        try data.write(to: url, options: .atomic)
        return url
    }

    // MARK: - Internal

    /// Runs a request whose response is the `{ ok, data, error }` envelope and hands back the raw
    /// `data` field, leaving the shape cast to the caller. Every raw read of a stamped endpoint,
    /// from any screen, also feeds the SIM identity tracker.
    private func envelopeData(
        method: String,
        path: String,
        body: Data?,
        retryOnUnauthorized: Bool = true
    ) async throws -> Any? {
        let payload = try await send(
            method: method,
            path: path,
            body: body,
            retryOnUnauthorized: retryOnUnauthorized
        ) { data -> Any? in
            guard let json = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                throw AgentError.decodingError("响应不是 JSON 对象")
            }
            guard let ok = json["ok"] as? Bool, ok else {
                throw AgentError.serverError(json["error"] as? String ?? "未知错误")
            }
            return json["data"]
        }
        if identity.observe(payload as? [String: Any]) { identityRevision += 1 }
        return payload
    }

    /// Builds the request on the main actor, runs and parses it off the main actor, and gives the
    /// 401 hook one chance to refresh the session before the failure escapes.
    private func send<T>(
        method: String,
        path: String,
        body: Data?,
        authenticated: Bool = true,
        retryOnUnauthorized: Bool = true,
        allowCompat: Bool = true,
        parse: @escaping @Sendable (Data) throws -> T
    ) async throws -> T {
        // The battery detail needs two replies: capacity and temperature from the
        // dashboard, the ETAs from the agent's own battery-info.
        if allowCompat, method == "GET", path == "/api/device/battery-info" {
            let dashboard = try await rawSource("/api/dashboard")
            // `battery-info` reports the ETAs as null; `battery/detail` carries the
            // firmware's own seconds, so that is the source for the two times.
            let info = try await rawSource("/api/device/battery/detail")
            return try parse(try AgentCompat.batteryInfo(dashboard: dashboard, info: info))
        }
        if allowCompat, AgentCompat.handles(path, method: method) {
            let source = try await rawSource(AgentCompat.source(for: path))
            return try parse(try AgentCompat.body(for: path, source: source))
        }
        // Requests the agent takes on a different path, e.g. a profile switch.
        if allowCompat, let moved = AgentCompat.translate(method: method, path: path, body: body) {
            let reply = try await send(method: moved.method, path: moved.path, body: moved.body) { $0 }
            let shaped = (try? AgentCompat.body(for: path, source: reply)) ?? reply
            return try parse(shaped)
        }
        do {
            let request = try makeRequest(method: method, path: path, body: body, authenticated: authenticated)
            return try await AgentClient.perform(request, on: session, parse: parse).value
        } catch let error as AgentError where error.isUnauthorized {
            guard retryOnUnauthorized, authenticated, let onUnauthorized, await onUnauthorized() else { throw error }
            // Rebuilt so it picks up the token the hook just installed. Errors from here escape:
            // a request is retried at most once.
            let retry = try makeRequest(method: method, path: path, body: body, authenticated: true)
            return try await AgentClient.perform(retry, on: session, parse: parse).value
        }
    }

    /// A reply straight from the agent, cached for a second so a poll tick costs
    /// one read per source rather than one per caller.
    private func rawSource(_ path: String) async throws -> Data {
        if let cached = await sources.value(for: path, ttl: 1.0) { return cached }
        let data = try await send(method: "GET", path: path, body: nil, allowCompat: false) { $0 }
        await sources.store(data, for: path)
        return data
    }

    private func makeRequest(method: String, path: String, body: Data?, authenticated: Bool) throws -> URLRequest {
        guard let url = URL(string: baseURL + path) else {
            throw AgentError.serverUnreachable
        }

        var req = URLRequest(url: url)
        req.httpMethod = method
        if body != nil {
            req.setValue("application/json", forHTTPHeaderField: "Content-Type")
        }
        req.httpBody = body

        if authenticated, let token {
            req.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        }
        return req
    }

    /// The off-actor half of a request: transport plus parse, neither of which needs the main
    /// actor and both of which are the expensive part of a poll tick.
    private nonisolated static func perform<T>(
        _ request: URLRequest,
        on session: URLSession,
        parse: @escaping @Sendable (Data) throws -> T
    ) async throws -> UnsafeTransfer<T> {
        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await session.data(for: request)
        } catch let error as URLError {
            throw translate(error)
        } catch {
            throw AgentError.networkError(error)
        }

        guard let httpResponse = response as? HTTPURLResponse else {
            throw AgentError.serverUnreachable
        }

        switch httpResponse.statusCode {
        case 200...299:
            return UnsafeTransfer(value: try parse(data))
        case 401:
            throw AgentError.unauthorized
        default:
            let message = String(data: data, encoding: .utf8) ?? "HTTP 状态码 \(httpResponse.statusCode)"
            throw AgentError.serverError(message)
        }
    }

    private nonisolated static func translate(_ error: URLError) -> AgentError {
        switch error.code {
        case .timedOut:
            return .timeout
        case .cancelled:
            return .cancelled
        case .cannotConnectToHost, .notConnectedToInternet, .networkConnectionLost, .cannotFindHost:
            return .serverUnreachable
        default:
            return .networkError(error)
        }
    }

    private nonisolated static func decodeEnvelope<T: Decodable>(_ data: Data) throws -> T {
        do {
            // A fresh decoder per call: parsing now happens concurrently off the main actor, and
            // JSONDecoder is a class that cannot be shared across those tasks.
            let wrapper = try JSONDecoder().decode(AgentResponse<T>.self, from: data)
            guard wrapper.ok else {
                throw AgentError.serverError(wrapper.error ?? "未知错误")
            }
            guard let result = wrapper.data else {
                throw AgentError.decodingError("响应成功但数据为空")
            }
            return result
        } catch let error as AgentError {
            throw error
        } catch {
            throw AgentError.decodingError(error.localizedDescription)
        }
    }

    private func encodeBody(_ body: (any Encodable)?) throws -> Data? {
        try body.map { try JSONEncoder().encode($0) }
    }
}

// MARK: - Response wrapper

struct AgentResponse<T: Decodable>: Decodable {
    let ok: Bool
    let data: T?
    let error: String?
}

// MARK: - Actor transfer

/// Carries a parsed payload from the off-actor parse step back to the main actor.
///
/// The values involved (`[String: Any]`, `Any?`, arbitrary decoded models) cannot conform to
/// `Sendable`, and Swift 5 has no `sending` parameter modifier. The transfer is nonetheless safe:
/// each value is created inside the parse closure, is uniquely owned by the box, and is unwrapped
/// exactly once by the caller — the producing task keeps no reference, so there is nothing shared
/// to race on.
private struct UnsafeTransfer<T>: @unchecked Sendable {
    let value: T
}
