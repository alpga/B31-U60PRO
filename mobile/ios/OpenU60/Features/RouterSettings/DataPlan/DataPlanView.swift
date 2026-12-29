import SwiftUI

struct DataPlanView: View {
    @Bindable var viewModel: DataPlanViewModel

    var body: some View {
        List {
            if let msg = viewModel.message {
                Section {
                    Text(msg)
                        .font(.subheadline)
                        .foregroundStyle(viewModel.messageIsError ? .red : .green)
                }
            }

            Section("本月用量") {
                let ratio = viewModel.quotaBytes > 0
                    ? min(1.0, max(0.0, viewModel.cycleBytes / viewModel.quotaBytes))
                    : 0
                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                        Text(ByteFormatter.human(viewModel.cycleBytes))
                            .font(.title3.bold())
                        if viewModel.quotaBytes > 0 {
                            Text("/ \(ByteFormatter.human(viewModel.quotaBytes))")
                                .foregroundStyle(.secondary)
                        }
                        Spacer()
                        Text(viewModel.quotaBytes > 0 ? String(format: "%.1f%%", viewModel.percent) : "未设额度")
                            .font(.subheadline.monospacedDigit())
                            .foregroundStyle(ratio >= 1 ? .red : (ratio >= 0.8 ? .orange : .green))
                    }
                    ProgressView(value: ratio)
                        .tint(ratio >= 1 ? .red : (ratio >= 0.8 ? .orange : .green))
                }
                .padding(.vertical, 4)

                LabeledContent("今日用量", value: ByteFormatter.human(viewModel.todayBytes))
                LabeledContent("距重置还有", value: "\(viewModel.daysLeft) 天")
                LabeledContent("重置日", value: "每月 \(JSONValue.int(viewModel.plan["reset_day"])) 日")
            }

            Section {
                Toggle("启用流量套餐提醒", isOn: $viewModel.enabled)
                HStack {
                    Text("每月额度 (GB)")
                    Spacer()
                    TextField("不限", text: $viewModel.quotaGB)
                        .keyboardType(.decimalPad)
                        .multilineTextAlignment(.trailing)
                        .frame(maxWidth: 120)
                }
                Stepper("提醒阈值：\(viewModel.alertPercent)%", value: $viewModel.alertPercent, in: 0...100, step: 5)
                Stepper("每月重置日：\(viewModel.resetDay) 日", value: $viewModel.resetDay, in: 1...28)
                Button {
                    Task { await viewModel.save() }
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
            } header: {
                Text("套餐设置")
            } footer: {
                Text("套餐保存在设备固件的月限额设置中，与原生控制台一致；达到阈值时由 Agent 生成提醒。额度留空或填 0 表示不限额。")
            }
        }
        .navigationTitle("流量套餐")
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
