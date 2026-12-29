import SwiftUI

struct AlertsView: View {
    @Bindable var viewModel: AlertsViewModel

    var body: some View {
        List {
            if let msg = viewModel.message {
                Section {
                    Text(msg)
                        .font(.subheadline)
                        .foregroundStyle(viewModel.messageIsError ? .red : .green)
                }
            }

            if viewModel.items.isEmpty {
                Section {
                    ContentUnavailableView(
                        "暂无通知",
                        systemImage: "bell.slash",
                        description: Text("路由器会在电量低、无服务、流量超限、温度过高等情况下在这里记录通知。")
                    )
                }
            } else {
                Section {
                    ForEach(Array(viewModel.items.enumerated()), id: \.offset) { _, item in
                        alertRow(item)
                    }
                } header: {
                    Text("未读 \(viewModel.unackedCount) 条，共 \(viewModel.items.count) 条")
                }
            }
        }
        .navigationTitle("通知中心")
        .toolbar {
            ToolbarItemGroup(placement: .topBarTrailing) {
                if viewModel.unackedCount > 0 {
                    Button("全部已读") {
                        Task { await viewModel.ackAll() }
                    }
                    .disabled(viewModel.isLoading)
                }
                if viewModel.items.contains(where: { JSONValue.bool($0["acked"]) }) {
                    Button("清除已读", role: .destructive) {
                        Task { await viewModel.clearAcked() }
                    }
                    .disabled(viewModel.isLoading)
                }
            }
        }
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

    @ViewBuilder
    private func alertRow(_ item: [String: Any]) -> some View {
        let level = JSONValue.string(item["level"])
        let acked = JSONValue.bool(item["acked"])
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: AlertLevelStyle.icon(level))
                .foregroundStyle(AlertLevelStyle.color(level))
                .padding(.top, 2)
            VStack(alignment: .leading, spacing: 4) {
                HStack {
                    Text(JSONValue.string(item["title"]))
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(acked ? .secondary : .primary)
                    Spacer()
                    Text(UnixTime.string(JSONValue.double(item["at"])))
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
                if !JSONValue.string(item["body"]).isEmpty {
                    Text(JSONValue.string(item["body"]))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                HStack(spacing: 8) {
                    Text(JSONValue.string(item["code"]))
                        .font(.caption2.monospaced())
                        .foregroundStyle(.tertiary)
                    if acked {
                        Text("已读")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                    } else {
                        Button("标记已读") {
                            Task { await viewModel.ack(item) }
                        }
                        .font(.caption)
                        .buttonStyle(.borderless)
                        .disabled(viewModel.isLoading)
                    }
                }
            }
        }
        .opacity(acked ? 0.7 : 1)
    }
}
