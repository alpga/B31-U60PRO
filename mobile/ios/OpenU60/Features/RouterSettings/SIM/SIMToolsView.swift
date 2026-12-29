import SwiftUI

struct SIMToolsView: View {
    @Bindable var viewModel: SIMToolsViewModel

    var body: some View {
        List {
            if let msg = viewModel.message {
                Section {
                    Text(msg)
                        .font(.subheadline)
                        .foregroundStyle(viewModel.messageIsError ? .red : .green)
                }
            }

            Section("物理槽位") {
                if viewModel.slots.isEmpty {
                    Text("未读取到槽位信息")
                        .foregroundStyle(.secondary)
                }
                ForEach(Array(viewModel.slots.enumerated()), id: \.offset) { _, slot in
                    VStack(alignment: .leading, spacing: 4) {
                        HStack {
                            Text("槽位 \(JSONValue.int(slot["logical"]))")
                                .font(.subheadline.weight(.semibold))
                            Spacer()
                            Text(JSONValue.bool(slot["present"]) ? "已插入" : "空")
                                .font(.caption)
                                .foregroundStyle(JSONValue.bool(slot["present"]) ? .green : .secondary)
                            if JSONValue.bool(slot["active"]) {
                                Text("当前使用")
                                    .font(.caption2)
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 2)
                                    .background(Color.accentColor.opacity(0.15), in: Capsule())
                            }
                        }
                        if let iccid = JSONValue.optionalString(slot["iccid"]) {
                            LabeledContent("ICCID", value: iccid)
                                .font(.caption)
                        }
                        if JSONValue.bool(slot["euicc"]) {
                            LabeledContent("类型", value: "eUICC")
                                .font(.caption)
                            if let eid = JSONValue.optionalString(slot["eid"]) {
                                Text("EID: \(eid)")
                                    .font(.caption2.monospaced())
                                    .foregroundStyle(.secondary)
                                    .textSelection(.enabled)
                            }
                        }
                    }
                    .padding(.vertical, 2)
                }
            }

            Section("卡内应用 (EF_DIR)") {
                LabeledContent("STK Applet", value: JSONValue.bool(viewModel.efDir["stk_applet"]) ? "存在" : "未检测到")
                if let err = JSONValue.optionalString(viewModel.efDir["stk_error"]) {
                    Text(err)
                        .font(.caption)
                        .foregroundStyle(.orange)
                }
                if let note = JSONValue.optionalString(viewModel.efDir["note"]) {
                    Text(note)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                let aids = JSONValue.stringArray(viewModel.efDir["aids"])
                let labels = JSONValue.stringArray(viewModel.efDir["labels"])
                if aids.isEmpty {
                    Text("未读取到 AID")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                } else {
                    ForEach(Array(aids.enumerated()), id: \.offset) { index, aid in
                        VStack(alignment: .leading, spacing: 2) {
                            Text(index < labels.count ? labels[index] : "—")
                                .font(.caption)
                            Text(aid)
                                .font(.caption2.monospaced())
                                .foregroundStyle(.secondary)
                                .textSelection(.enabled)
                        }
                    }
                }
            }

            Section {
                HStack {
                    Text("请求号")
                    Spacer()
                    TextField("60-120", text: $viewModel.profileID)
                        .keyboardType(.numberPad)
                        .multilineTextAlignment(.trailing)
                        .frame(maxWidth: 100)
                }
                Button {
                    Task { await viewModel.sendProfile() }
                } label: {
                    HStack {
                        if viewModel.isSending {
                            ProgressView()
                                .controlSize(.small)
                        }
                        Text("发送 TERMINAL PROFILE")
                    }
                }
                .disabled(viewModel.isSending)
                if !viewModel.profileResult.isEmpty {
                    Text(viewModel.profileResult)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            } header: {
                Text("终端能力配置")
            } footer: {
                Text("向 SIM 卡发送 TERMINAL PROFILE（TS 51.014）宣告终端能力，默认请求号 68。")
            }

            Section {
                TextField("十六进制数据（不含 80 C2 头）", text: $viewModel.envelopeInput)
                    .font(.footnote.monospaced())
                    .autocorrectionDisabled()
                    .textInputAutocapitalization(.never)
                Button {
                    Task { await viewModel.sendEnvelope() }
                } label: {
                    HStack {
                        if viewModel.isSending {
                            ProgressView()
                                .controlSize(.small)
                        }
                        Text(viewModel.isSending ? "发送中…" : "发送 ENVELOPE")
                    }
                }
                .disabled(viewModel.isSending || viewModel.envelopeInput.isEmpty)

                if !viewModel.envelopeStatus.isEmpty {
                    LabeledContent("状态字", value: viewModel.envelopeStatus)
                    if !viewModel.envelopeResponse.isEmpty {
                        Text(viewModel.envelopeResponse)
                            .font(.caption2.monospaced())
                            .textSelection(.enabled)
                    }
                }
            } header: {
                Text("原始 ENVELOPE")
            } footer: {
                Text("在 USIM 逻辑通道上发送 80 C2 指令，用于直接驱动 SIM Toolkit。")
            }
        }
        .navigationTitle("SIM 工具")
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
