import SwiftUI

struct TTLSettingsView: View {
    @Bindable var viewModel: TTLSettingsViewModel

    var body: some View {
        List {
            if let msg = viewModel.message {
                Section {
                    Text(msg)
                        .font(.subheadline)
                        .foregroundStyle(viewModel.messageIsError ? .red : .green)
                }
            }

            Section("当前状态") {
                LabeledContent("IPv4 TTL 规则") {
                    Text(viewModel.active ? "已生效" : "未设置")
                        .foregroundStyle(viewModel.active ? .green : .secondary)
                }
                LabeledContent("IPv6 HL 规则") {
                    Text(viewModel.ipv6Active ? "已生效" : "未设置")
                        .foregroundStyle(viewModel.ipv6Active ? .green : .secondary)
                }
                if viewModel.ttlValue > 0 {
                    LabeledContent("当前值", value: "\(viewModel.ttlValue)")
                }
            }

            Section {
                HStack {
                    Text("TTL / HL")
                    Spacer()
                    TextField("1-255", text: $viewModel.ttlInput)
                        .keyboardType(.numberPad)
                        .multilineTextAlignment(.trailing)
                        .frame(maxWidth: 100)
                }
                HStack(spacing: 8) {
                    ForEach(["64", "128", "255"], id: \.self) { preset in
                        Button(preset) {
                            viewModel.ttlInput = preset
                        }
                        .buttonStyle(.bordered)
                    }
                }
                Button {
                    Task { await viewModel.apply() }
                } label: {
                    HStack {
                        Spacer()
                        if viewModel.isApplying {
                            ProgressView()
                        } else {
                            Text("应用 TTL 设置").bold()
                        }
                        Spacer()
                    }
                }
                .disabled(viewModel.isApplying)

                Button("清除 TTL/HL 规则", role: .destructive) {
                    Task { await viewModel.clear() }
                }
                .disabled(viewModel.isApplying)
            } header: {
                Text("设置")
            } footer: {
                Text("在 iptables/ip6tables 的 mangle 表 PREROUTING 链上修改来自 br-lan 的报文 TTL，用于热点共享。规则同时写入 /data/local/tmp/start_ttl.sh 以便开机恢复。")
            }
        }
        .navigationTitle("TTL 设置")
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
