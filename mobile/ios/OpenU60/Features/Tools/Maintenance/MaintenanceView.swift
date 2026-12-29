import SwiftUI

struct MaintenanceView: View {
    @Bindable var viewModel: MaintenanceViewModel

    var body: some View {
        List {
            if let msg = viewModel.message {
                Section {
                    Text(msg)
                        .font(.subheadline)
                        .foregroundStyle(viewModel.messageIsError ? .red : .green)
                }
            }

            Section("Agent 版本") {
                LabeledContent("版本", value: viewModel.agentVersion.isEmpty ? "—" : viewModel.agentVersion)
                LabeledContent("API 版本", value: viewModel.apiVersion > 0 ? "\(viewModel.apiVersion)" : "—")
            }

            Section {
                Picker("目标用途偏好", selection: $viewModel.usage) {
                    Text("数据优先 (data)").tag("data")
                    Text("语音优先 (voice)").tag("voice")
                }
                Picker("语音域偏好", selection: $viewModel.voiceDomain) {
                    Text("不修改").tag("")
                    Text("仅 CS").tag("cs")
                    Text("仅 PS").tag("ps")
                    Text("CS 优先").tag("cs-preferred")
                    Text("PS 优先").tag("ps-preferred")
                }
                Button {
                    Task { await viewModel.applyUsage() }
                } label: {
                    HStack {
                        Spacer()
                        if viewModel.isBusy {
                            ProgressView()
                        } else {
                            Text("应用网络偏好").bold()
                        }
                        Spacer()
                    }
                }
                .disabled(viewModel.isBusy)
            } header: {
                Text("网络偏好")
            } footer: {
                Text("通过 QMI NAS 写入终端的永久用途偏好（Agent 仅提供写入接口，此处不读取设备当前值）。日常保持数据优先可避免 5G-A 退回 5G；语音注册阶段才临时切到语音优先。")
            }

            Section {
                Button {
                    Task { await viewModel.dropCaches() }
                } label: {
                    HStack {
                        Label("清理系统缓存", systemImage: "trash")
                        Spacer()
                        if let freed = viewModel.freedKB {
                            Text("上次释放 \(freed) KB")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    }
                }
                .disabled(viewModel.isBusy)

                Button {
                    viewModel.showRestartConfirm = true
                } label: {
                    Label("重启 Agent", systemImage: "arrow.clockwise")
                }
                .disabled(viewModel.isBusy)
            } header: {
                Text("系统维护")
            } footer: {
                Text("清理缓存会执行 sync 并丢弃内核页缓存；重启 Agent 约 2 秒后恢复服务。")
            }

            Section {
                Button(role: .destructive) {
                    viewModel.showShutdownConfirm = true
                } label: {
                    Label("关闭设备电源", systemImage: "power")
                }
                .disabled(viewModel.isBusy)
            } header: {
                Text("危险操作")
            } footer: {
                Text("关机后需要手动按电源键开机。")
            }
        }
        .navigationTitle("系统维护")
        .refreshable { await viewModel.refresh() }
        .overlay {
            if viewModel.isLoading {
                ProgressView()
                    .padding()
                    .background(Color(.systemBackground).opacity(0.85), in: RoundedRectangle(cornerRadius: 8))
            }
        }
        .task { await viewModel.refresh() }
        .confirmationDialog("确定要重启 Agent 吗？", isPresented: $viewModel.showRestartConfirm, titleVisibility: .visible) {
            Button("重启 Agent", role: .destructive) {
                Task { await viewModel.restartAgent() }
            }
            Button("取消", role: .cancel) {}
        } message: {
            Text("重启期间控制面板会短暂无法访问。")
        }
        .confirmationDialog("确定要关闭设备电源吗？", isPresented: $viewModel.showShutdownConfirm, titleVisibility: .visible) {
            Button("关机", role: .destructive) {
                Task { await viewModel.shutdownDevice() }
            }
            Button("取消", role: .cancel) {}
        } message: {
            Text("设备将立即断电，网络和热点都会中断。")
        }
    }
}
