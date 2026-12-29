import SwiftUI

struct SystemTimeView: View {
    @Bindable var viewModel: SystemTimeViewModel

    var body: some View {
        List {
            if let msg = viewModel.message {
                Section {
                    Text(msg)
                        .font(.subheadline)
                        .foregroundStyle(viewModel.messageIsError ? .red : .green)
                }
            }

            Section("设备时间") {
                LabeledContent("本地时间", value: viewModel.localTime)
                LabeledContent("UTC", value: viewModel.utcTime)
                LabeledContent("时区", value: "\(viewModel.zone)（UTC\(viewModel.offsetLabel)）")
                LabeledContent("来源", value: viewModel.source)
                LabeledContent("时间模式", value: viewModel.timeMode)
                LabeledContent("NTP 服务器", value: viewModel.ntpServer.isEmpty ? "—" : viewModel.ntpServer)
                LabeledContent("上次同步", value: UnixTime.string(viewModel.lastSync))
                if !viewModel.lastSyncServer.isEmpty {
                    LabeledContent("上次同步服务器", value: viewModel.lastSyncServer)
                }
                if !viewModel.lastSyncError.isEmpty {
                    Text(viewModel.lastSyncError)
                        .font(.caption)
                        .foregroundStyle(.red)
                }
                Button("立即同步时间") {
                    Task { await viewModel.syncNow() }
                }
                .disabled(viewModel.isSaving)
            }

            Section {
                Toggle("自动对时 (NTP)", isOn: Binding(
                    get: { viewModel.timeAuto },
                    set: { on in Task { await viewModel.setTimeAuto(on) } }
                ))
                .disabled(viewModel.isSaving)
            } footer: {
                Text("开启后设备会通过网络自动校时；关闭后可手动设置时间或只使用本地时钟。")
            }

            Section("时区") {
                Picker("时区模式", selection: Binding(
                    get: { viewModel.tzMode },
                    set: { mode in
                        viewModel.tzMode = mode
                        Task { await viewModel.setZoneMode(mode, zone: viewModel.selectedZone) }
                    }
                )) {
                    Text("自动（跟随网络）").tag("auto")
                    Text("手动选择").tag("manual")
                }
                .pickerStyle(.segmented)
                .disabled(viewModel.isSaving)

                if viewModel.tzMode == "manual" {
                    NavigationLink {
                        TimeZonePickerView(
                            zones: viewModel.zones,
                            selected: viewModel.selectedZone
                        ) { name in
                            viewModel.selectedZone = name
                            Task { await viewModel.setZoneMode("manual", zone: name) }
                        }
                    } label: {
                        LabeledContent("时区", value: viewModel.selectedZone.isEmpty ? "未选择" : viewModel.selectedZone)
                    }
                }
            }

            Section {
                DatePicker("手动时间", selection: $viewModel.manualDate, displayedComponents: [.date, .hourAndMinute])
                Button("设置设备时间") {
                    Task { await viewModel.applyManualTime() }
                }
                .disabled(viewModel.isSaving)
            } header: {
                Text("手动设置时间")
            } footer: {
                Text("写入手动时间后，自动对时会被关闭，避免被 NTP 覆盖。")
            }
        }
        .navigationTitle("系统时间")
        .refreshable { await viewModel.refresh() }
        .overlay {
            if viewModel.isLoading {
                ProgressView()
                    .padding()
                    .background(Color(.systemBackground).opacity(0.85), in: RoundedRectangle(cornerRadius: 8))
            }
        }
        .task { await viewModel.refresh() }
    }
}

/// Searchable list of the agent's supported time zones.
struct TimeZonePickerView: View {
    let zones: [[String: Any]]
    let selected: String
    let onSelect: (String) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var query = ""

    private var filtered: [[String: Any]] {
        let trimmed = query.trimmingCharacters(in: .whitespaces)
        guard !trimmed.isEmpty else { return zones }
        return zones.filter { JSONValue.string($0["name"]).localizedCaseInsensitiveContains(trimmed) }
    }

    var body: some View {
        List {
            ForEach(Array(filtered.enumerated()), id: \.offset) { _, zone in
                let name = JSONValue.string(zone["name"])
                Button {
                    onSelect(name)
                    dismiss()
                } label: {
                    HStack {
                        Text(name)
                            .foregroundStyle(.primary)
                        Spacer()
                        Text(offsetText(JSONValue.optionalInt(zone["offset_minutes"])))
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(.secondary)
                        if name == selected {
                            Image(systemName: "checkmark")
                                .foregroundStyle(.tint)
                        }
                    }
                }
            }
        }
        .searchable(text: $query, prompt: "搜索时区")
        .navigationTitle("选择时区")
    }

    private func offsetText(_ minutes: Int?) -> String {
        guard let minutes else { return "" }
        let sign = minutes < 0 ? "-" : "+"
        let value = Swift.abs(minutes)
        return String(format: "UTC%@%02d:%02d", sign, value / 60, value % 60)
    }
}
