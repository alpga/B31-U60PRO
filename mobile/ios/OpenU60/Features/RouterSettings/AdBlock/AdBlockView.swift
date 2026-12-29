import SwiftUI

struct AdBlockView: View {
    @Bindable var viewModel: AdBlockViewModel

    var body: some View {
        List {
            if let msg = viewModel.message {
                Section {
                    Text(msg)
                        .font(.subheadline)
                        .foregroundStyle(viewModel.messageIsError ? .red : .green)
                }
            }

            Section("广告拦截") {
                Toggle("启用广告拦截", isOn: Binding(
                    get: { viewModel.enabled },
                    set: { on in Task { await viewModel.setEnabled(on) } }
                ))
                .disabled(viewModel.isLoading)

                LabeledContent("实际生效", value: viewModel.active ? "是" : "否")
                if viewModel.isPaused {
                    LabeledContent("暂停剩余") {
                        Text(UnixTime.duration(viewModel.pausedUntil - Date().timeIntervalSince1970))
                            .foregroundStyle(.orange)
                    }
                }
                if !viewModel.lastError.isEmpty {
                    Text(viewModel.lastError)
                        .font(.caption)
                        .foregroundStyle(.red)
                }
            }

            Section("暂停 / 恢复") {
                if viewModel.isPaused {
                    Button("立即恢复拦截") {
                        Task { await viewModel.resume() }
                    }
                    .disabled(viewModel.isLoading)
                } else {
                    HStack {
                        Button("暂停 15 分钟") { Task { await viewModel.pause(minutes: 15) } }
                            .buttonStyle(.bordered)
                        Button("暂停 1 小时") { Task { await viewModel.pause(minutes: 60) } }
                            .buttonStyle(.bordered)
                        Button("暂停 4 小时") { Task { await viewModel.pause(minutes: 240) } }
                            .buttonStyle(.bordered)
                    }
                    .disabled(viewModel.isLoading)
                }
            }

            Section("拦截列表") {
                LabeledContent("规则数", value: "\(JSONValue.int(viewModel.list["domains"]))")
                LabeledContent("更新时间", value: UnixTime.string(JSONValue.double(viewModel.list["updated_at"])))
                if let source = JSONValue.optionalString(viewModel.list["source"]) {
                    Text(source)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .textSelection(.enabled)
                }
                Button(viewModel.list["updating"] as? Bool == true ? "正在更新…" : "立即更新列表") {
                    Task { await viewModel.updateList() }
                }
                .disabled(viewModel.isLoading || viewModel.list["updating"] as? Bool == true)
            }

            Section("最近 24 小时统计") {
                LabeledContent("DNS 查询", value: "\(JSONValue.int(viewModel.stats["queries_24h"]))")
                LabeledContent("已拦截", value: "\(JSONValue.int(viewModel.stats["blocked_24h"]))")
                LabeledContent("拦截率", value: String(format: "%.1f%%", JSONValue.double(viewModel.stats["block_rate"]) * 100))
                LabeledContent("设备数", value: "\(JSONValue.int(viewModel.stats["devices_24h"]))（当前 \(JSONValue.int(viewModel.stats["devices_now"]))）")

                let top = JSONValue.dictArray(viewModel.stats["top"])
                if !top.isEmpty {
                    ForEach(Array(top.enumerated()), id: \.offset) { _, item in
                        HStack {
                            Text(JSONValue.string(item["domain"]))
                                .font(.caption)
                                .lineLimit(1)
                            Spacer()
                            Text("\(JSONValue.int(item["count"]))")
                                .font(.caption.monospacedDigit())
                                .foregroundStyle(.secondary)
                        }
                    }
                }
            }

            Section {
                HStack {
                    TextField("要放行的域名", text: $viewModel.newAllowDomain)
                        .keyboardType(.URL)
                        .textContentType(.URL)
                        .autocorrectionDisabled()
                        .textInputAutocapitalization(.never)
                    Button("添加") {
                        Task { await viewModel.addAllowDomain() }
                    }
                    .disabled(viewModel.isLoading || viewModel.newAllowDomain.trimmingCharacters(in: .whitespaces).isEmpty)
                }
            } header: {
                Text("白名单")
            } footer: {
                Text("白名单中的域名不会被拦截，修改后立即生效。")
            }

            if !viewModel.allowList.isEmpty {
                Section("已放行域名") {
                    ForEach(viewModel.allowList, id: \.self) { domain in
                        HStack {
                            Text(domain)
                                .font(.caption)
                            Spacer()
                            Button(role: .destructive) {
                                Task { await viewModel.removeAllowDomain(domain) }
                            } label: {
                                Image(systemName: "trash")
                            }
                            .disabled(viewModel.isLoading)
                        }
                    }
                }
            }
        }
        .navigationTitle("广告拦截")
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
