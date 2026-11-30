import SwiftUI

@Observable
@MainActor
final class BandLockViewModel {
    var config: BandConfig = .empty
    /// Bands this firmware can lock; anything else is shown greyed out.
    var supportedNR: Set<String> = []
    var supportedLTE: Set<String> = []
    var isLoading: Bool = false
    var message: String?
    var messageIsError: Bool = false

    private let client: AgentClient
    private let authManager: AuthManager

    init(client: AgentClient, authManager: AuthManager) {
        self.client = client
        self.authManager = authManager
    }

    func toggleNRNsaBand(_ band: String) {
        if config.nrNsaBands.contains(band) {
            config.nrNsaBands.remove(band)
        } else {
            config.nrNsaBands.insert(band)
        }
    }

    func toggleNRBand(_ band: String) {
        if config.nrBands.contains(band) {
            config.nrBands.remove(band)
        } else {
            config.nrBands.insert(band)
        }
    }

    func toggleLTEBand(_ band: String) {
        if config.lteBands.contains(band) {
            config.lteBands.remove(band)
        } else {
            config.lteBands.insert(band)
        }
    }

    /// Locks one 5G mode on its own: SA and NSA are separate settings on the modem.
    func applyNRLock(mode: String) async {
        let nsa = mode.uppercased() == "NSA"
        let bands = nsa ? config.nrNsaBands : config.nrBands
        guard !bands.isEmpty else {
            showMessage("请至少选择一个 5G \(mode) 频段", isError: true)
            return
        }
        isLoading = true
        let bandStr = nsa ? config.nrNsaBandString : config.nrBandString

        do {
            let _ = try await client.postJSON(
                "/api/cell/band/nr",
                body: ["nr5g_type": mode, "nr5g_band": bandStr]
            )
            showMessage("5G \(mode) 频段已锁定：\(bandStr)", isError: false)
        } catch {
            showMessage("失败：\(error.localizedDescription)", isError: true)
        }
        isLoading = false
    }

    /// Reads what the modem currently holds so the screen opens on the real state.
    func loadCurrentLocks() async {
        do {
            let data = try await client.getJSON("/api/cell/band")
            config.nrBands = Self.bandSet(data["nr5g_sa_band_lock"])
            config.nrNsaBands = Self.bandSet(data["nr5g_nsa_band_lock"])
            config.lteBands = Self.bandSet(data["lte_band_lock"])
            supportedNR = Self.bandSet(data["supported_nr_bands"])
            supportedLTE = Self.bandSet(data["supported_lte_bands"])
        } catch {
            // A missing lock list is not worth an error banner; the grid just starts empty.
        }
    }

    private static func bandSet(_ value: Any?) -> Set<String> {
        if let list = value as? [Any] {
            return Set(list.compactMap { item in
                if let s = item as? String { return s }
                if let n = item as? Int { return String(n) }
                return nil
            })
        }
        guard let text = value as? String, !text.isEmpty, !text.hasPrefix("0x") else { return [] }
        return Set(text.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) })
    }

    func applyLTELock() async {
        guard !config.lteBands.isEmpty else {
            showMessage("请至少选择一个 LTE 频段", isError: true)
            return
        }
        isLoading = true

        do {
            let _ = try await client.postJSON("/api/cell/band/lte", body: [
                "is_lte_band": "1",
                "lte_band_mask": config.lteBandString,
                "is_gw_band": "0",
                "gw_band_mask": ""
            ])
            showMessage("LTE 频段已锁定：\(config.lteBandString)", isError: false)
        } catch {
            showMessage("失败：\(error.localizedDescription)", isError: true)
        }
        isLoading = false
    }

    func unlockAll() async {
        isLoading = true

        do {
            let _ = try await client.postJSON("/api/cell/band/reset")
            config = .empty
            showMessage("全部频段已解锁", isError: false)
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
