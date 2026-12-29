import SwiftUI

struct WiFiUplinkView: View {
    @Bindable var viewModel: WiFiUplinkViewModel

    var body: some View {
        List {
            if let msg = viewModel.message {
                Section {
                    Text(msg)
                        .font(.subheadline)
                        .foregroundStyle(viewModel.messageIsError ? .red : .green)
                }
            }

            Section("Wi-Fi 中继") {
                Toggle("启用 Wi-Fi 中继", isOn: Binding(
                    get: { viewModel.enabled },
                    set: { on in Task { await viewModel.setEnabled(on) } }
                ))
                .disabled(viewModel.isSaving)

                LabeledContent("状态") {
                    Text(viewModel.stateLabel)
                        .foregroundStyle(viewModel.stateColor)
                }
                if !viewModel.reason.isEmpty {
                    Text(viewModel.reason)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                if let ssid = JSONValue.optionalString(viewModel.data["ssid"]) {
                    LabeledContent("当前网络", value: ssid)
                }
                if let band = JSONValue.optionalString(viewModel.data["band"]) {
                    let channel = JSONValue.optionalInt(viewModel.data["channel"]).map { " / 信道 \($0)" } ?? ""
                    LabeledContent("频段", value: band + channel)
                }
                if let signal = JSONValue.optionalInt(viewModel.data["signal"]) {
                    LabeledContent("信号强度", value: "\(signal) dBm")
                }
                if let ip = JSONValue.optionalString(viewModel.data["ip"]) {
                    LabeledContent("IP 地址", value: ip)
                }
                if let gateway = JSONValue.optionalString(viewModel.data["gateway"]) {
                    LabeledContent("网关", value: gateway)
                }
                let dns = JSONValue.stringArray(viewModel.data["dns"])
                if !dns.isEmpty {
                    LabeledContent("DNS", value: dns.joined(separator: ", "))
                }
                LabeledContent("互联网", value: viewModel.online ? "可用" : "不可用")
                LabeledContent("流量", value: "↓ \(ByteFormatter.human(JSONValue.double(viewModel.data["rx_bytes"])))  ↑ \(ByteFormatter.human(JSONValue.double(viewModel.data["tx_bytes"])))")
            }

            if viewModel.state == "needs_login" || viewModel.loginRemaining > 0 {
                Section {
                    if viewModel.loginRemaining > 0 {
                        LabeledContent("登录模式剩余", value: UnixTime.duration(viewModel.loginRemaining))
                        Button("关闭登录模式") {
                            Task { await viewModel.setLogin(false) }
                        }
                        .disabled(viewModel.isSaving)
                    } else {
                        Button("开启登录模式（10 分钟）") {
                            Task { await viewModel.setLogin(true) }
                        }
                        .disabled(viewModel.isSaving)
                    }
                    if let portal = JSONValue.optionalString(viewModel.data["portal_url"]) {
                        Text(portal)
                            .font(.caption)
                            .textSelection(.enabled)
                    }
                } header: {
                    Text("网页登录")
                } footer: {
                    Text("连接需要网页认证的网络时，开启登录模式后用手机或电脑打开认证页面完成登录。")
                }
            }

            Section {
                ForEach(Array(viewModel.networks.enumerated()), id: \.offset) { _, network in
                    HStack {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(JSONValue.string(network["ssid"]))
                            Text("\(WiFiUplinkViewModel.securityLabel(JSONValue.string(network["security"])))\(JSONValue.bool(network["hidden"]) ? " · 隐藏网络" : "")")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        Spacer()
                        Button(role: .destructive) {
                            Task { await viewModel.removeNetwork(network) }
                        } label: {
                            Image(systemName: "trash")
                        }
                        .disabled(viewModel.isSaving)
                    }
                }
                Button {
                    viewModel.prepareAdd(ssid: "", security: "wpa2")
                } label: {
                    Label("手动添加网络", systemImage: "plus.circle")
                }
                .disabled(viewModel.isSaving || viewModel.networks.count >= viewModel.maxNetworks)
            } header: {
                Text("已保存网络（\(viewModel.networks.count)/\(viewModel.maxNetworks)）")
            } footer: {
                Text("按列表顺序优先连接第一个在范围内的网络。")
            }

            Section("扫描附近网络") {
                Button {
                    Task { await viewModel.scan() }
                } label: {
                    HStack {
                        if viewModel.isScanning {
                            ProgressView()
                                .controlSize(.small)
                        }
                        Text(viewModel.isScanning ? "正在扫描…" : "扫描附近 Wi-Fi")
                    }
                }
                .disabled(viewModel.isScanning)

                ForEach(Array(viewModel.scanResults.enumerated()), id: \.offset) { _, network in
                    let supported = JSONValue.bool(network["supported"])
                    Button {
                        guard supported else { return }
                        viewModel.prepareAdd(
                            ssid: JSONValue.string(network["ssid"]),
                            security: JSONValue.string(network["security"])
                        )
                    } label: {
                        HStack {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(JSONValue.string(network["ssid"]).isEmpty ? "(隐藏网络)" : JSONValue.string(network["ssid"]))
                                    .foregroundStyle(supported ? .primary : .secondary)
                                Text("\(JSONValue.string(network["band"])) · 信道 \(JSONValue.optionalInt(network["channel"]).map(String.init) ?? "—") · \(WiFiUplinkViewModel.securityLabel(JSONValue.string(network["security"])))")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                            Spacer()
                            if let signal = JSONValue.optionalInt(network["signal"]) {
                                Text("\(signal) dBm")
                                    .font(.caption.monospacedDigit())
                                    .foregroundStyle(.secondary)
                            }
                        }
                    }
                    .disabled(!supported || viewModel.isSaving)
                }
            }
        }
        .navigationTitle("Wi-Fi 中继")
        .refreshable { await viewModel.refresh() }
        .overlay {
            if viewModel.isLoading {
                ProgressView()
                    .padding()
                    .background(Color(.systemBackground).opacity(0.85), in: RoundedRectangle(cornerRadius: 8))
            }
        }
        .task { await viewModel.refresh() }
        .sheet(isPresented: $viewModel.showAddSheet) {
            addSheet
        }
    }

    private var addSheet: some View {
        NavigationStack {
            Form {
                Section("网络") {
                    TextField("SSID", text: $viewModel.addSSID)
                        .autocorrectionDisabled()
                        .textInputAutocapitalization(.never)
                    Picker("加密方式", selection: $viewModel.addSecurity) {
                        Text("开放").tag("open")
                        Text("WPA2").tag("wpa2")
                        Text("WPA3").tag("wpa3")
                        Text("WPA2/WPA3").tag("wpa2_wpa3")
                    }
                    if viewModel.addSecurity != "open" {
                        SecureField("密码", text: $viewModel.addPassword)
                    }
                    Toggle("隐藏网络", isOn: $viewModel.addHidden)
                }
                Section {
                    Button {
                        Task { await viewModel.addNetwork() }
                    } label: {
                        HStack {
                            Spacer()
                            if viewModel.isSaving {
                                ProgressView()
                            } else {
                                Text("保存").bold()
                            }
                            Spacer()
                        }
                    }
                    .disabled(viewModel.isSaving)
                }
            }
            .navigationTitle("添加 Wi-Fi 网络")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("取消") { viewModel.showAddSheet = false }
                }
            }
        }
    }
}
