import Foundation

/// Lenient readers for the `[String: Any]` dictionaries `AgentClient.getJSON` returns.
///
/// The agent mixes strings and numbers in its JSON (firmware fields arrive as either), so every
/// accessor accepts both. Missing or null values read as empty / zero unless the `optional`
/// variant is used.
enum JSONValue {
    static func string(_ value: Any?) -> String {
        if let text = value as? String { return text }
        if let number = value as? NSNumber { return number.stringValue }
        return ""
    }

    static func optionalString(_ value: Any?) -> String? {
        guard let value, !(value is NSNull) else { return nil }
        let text = string(value)
        return text.isEmpty ? nil : text
    }

    static func int(_ value: Any?) -> Int {
        optionalInt(value) ?? 0
    }

    static func optionalInt(_ value: Any?) -> Int? {
        guard let value, !(value is NSNull) else { return nil }
        if let number = value as? NSNumber { return number.intValue }
        if let text = value as? String { return Int(text.trimmingCharacters(in: .whitespaces)) }
        return nil
    }

    static func double(_ value: Any?) -> Double {
        optionalDouble(value) ?? 0
    }

    static func optionalDouble(_ value: Any?) -> Double? {
        guard let value, !(value is NSNull) else { return nil }
        if let number = value as? NSNumber { return number.doubleValue }
        if let text = value as? String { return Double(text.trimmingCharacters(in: .whitespaces)) }
        return nil
    }

    static func bool(_ value: Any?) -> Bool {
        if let number = value as? NSNumber { return number.boolValue }
        if let text = value as? String { return text == "1" || text.lowercased() == "true" }
        return false
    }

    static func dict(_ value: Any?) -> [String: Any] {
        value as? [String: Any] ?? [:]
    }

    static func array(_ value: Any?) -> [Any] {
        value as? [Any] ?? []
    }

    static func dictArray(_ value: Any?) -> [[String: Any]] {
        value as? [[String: Any]] ?? []
    }

    static func stringArray(_ value: Any?) -> [String] {
        (value as? [Any] ?? []).map { string($0) }
    }
}

/// Human-readable byte counts, matching the agent's own `human()` (GB with two decimals, MB
/// below 1 GiB).
enum ByteFormatter {
    static func human(_ bytes: Double) -> String {
        let gb = bytes / 1_073_741_824.0
        if gb >= 1.0 { return String(format: "%.2f GB", gb) }
        let mb = bytes / 1_048_576.0
        if mb >= 1.0 { return String(format: "%.1f MB", mb) }
        let kb = bytes / 1024.0
        if kb >= 1.0 { return String(format: "%.1f KB", kb) }
        return String(format: "%.0f B", bytes)
    }
}

/// Unix-seconds formatting shared by the newer screens.
enum UnixTime {
    static func date(_ seconds: Double) -> Date {
        Date(timeIntervalSince1970: seconds)
    }

    static func string(_ seconds: Double, dateStyle: DateFormatter.Style = .medium, timeStyle: DateFormatter.Style = .short) -> String {
        guard seconds > 0 else { return "—" }
        let formatter = DateFormatter()
        formatter.dateStyle = dateStyle
        formatter.timeStyle = timeStyle
        return formatter.string(from: date(seconds))
    }

    /// "2 小时 5 分" style duration from seconds.
    static func duration(_ seconds: Double) -> String {
        let total = max(0, Int(seconds))
        let hours = total / 3600
        let minutes = (total % 3600) / 60
        let secs = total % 60
        if hours > 0 { return "\(hours) 小时 \(minutes) 分" }
        if minutes > 0 { return "\(minutes) 分 \(secs) 秒" }
        return "\(secs) 秒"
    }
}
