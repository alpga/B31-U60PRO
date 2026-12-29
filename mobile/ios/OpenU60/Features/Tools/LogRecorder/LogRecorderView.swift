import SwiftUI

struct LogRecorderView: View {
    @Bindable var viewModel: LogRecorderViewModel

    private let durations: [(label: String, secs: Int)] = [
        ("5 分钟", 300), ("15 分钟", 900), ("30 分钟", 1800),
        ("1 小时", 3600), ("6 小时", 21600), ("24 小时", 86400),
    ]
    private let intervals: [Int] = [1, 3, 5, 10, 30, 60]

    var body: some View {
        List {
            if let msg = viewModel.message {
                Section {
                    Text(msg)
                        .font(.subheadline)
                        .foregroundStyle(viewModel.messageIsError ? .red : .green)
                }
            }

            Section {
                Picker("日志类型", selection: Binding(
                    get: { viewModel.kind },
                    set: { newKind in Task { await viewModel.select(newKind) } }
                )) {
                    ForEach(LogKind.allCases) { kind in
                        Text(kind.title).tag(kind)
                    }
                }
                .pickerStyle(.segmented)
            }

            Section("记录状态") {
                LabeledContent("状态") {
                    Text(viewModel.running ? "记录中" : "已停止")
                        .foregroundStyle(viewModel.running ? .green : .secondary)
                }
                LabeledContent(viewModel.kind == .signal ? "样本数" : "事件数", value: "\(viewModel.count)")
                if viewModel.running || viewModel.elapsedSecs > 0 {
                    LabeledContent("已用 / 计划", value: "\(UnixTime.duration(viewModel.elapsedSecs)) / \(UnixTime.duration(viewModel.duration))")
                    if viewModel.duration > 0 {
                        ProgressView(value: min(1.0, viewModel.elapsedSecs / viewModel.duration))
                    }
                    LabeledContent("采样间隔", value: "\(viewModel.interval) 秒")
                }
                if viewModel.maxBytes > 0 {
                    LabeledContent("文件上限", value: ByteFormatter.human(viewModel.maxBytes))
                }
                if !viewModel.lastError.isEmpty {
                    Text(viewModel.lastError)
                        .font(.caption)
                        .foregroundStyle(.red)
                }
            }

            Section("开始记录") {
                Picker("记录时长", selection: $viewModel.durationSecs) {
                    ForEach(durations.indices, id: \.self) { index in
                        Text(durations[index].label).tag(durations[index].secs)
                    }
                }
                .disabled(viewModel.running || viewModel.isBusy)

                Picker("采样间隔", selection: $viewModel.intervalSecs) {
                    ForEach(intervals, id: \.self) { secs in
                        Text("\(secs) 秒").tag(secs)
                    }
                }
                .disabled(viewModel.running || viewModel.isBusy)

                if viewModel.running {
                    Button("停止记录", role: .destructive) {
                        Task { await viewModel.stop() }
                    }
                    .disabled(viewModel.isBusy)
                } else {
                    Button {
                        Task { await viewModel.start() }
                    } label: {
                        HStack {
                            Spacer()
                            if viewModel.isBusy {
                                ProgressView()
                            } else {
                                Text("开始记录").bold()
                            }
                            Spacer()
                        }
                    }
                    .disabled(viewModel.isBusy)
                }
            }

            Section {
                Button {
                    Task { await viewModel.download() }
                } label: {
                    HStack {
                        if viewModel.isBusy {
                            ProgressView()
                                .controlSize(.small)
                        }
                        Text("下载 CSV 文件")
                    }
                }
                .disabled(viewModel.isBusy)

                if let url = viewModel.downloadedURL {
                    LabeledContent("已下载", value: url.lastPathComponent)
                        .font(.caption)
                    ShareLink(item: url) {
                        Label("分享 / 导出 CSV", systemImage: "square.and.arrow.up")
                    }
                }
            } header: {
                Text("导出")
            } footer: {
                Text("日志保存在设备的 /data/local/tmp/\(viewModel.kind == .signal ? "signal" : "connection")_log.csv（最大 8 MB）。下载得到的是当前快照，记录过程中可多次下载。")
            }
        }
        .navigationTitle("日志记录")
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
