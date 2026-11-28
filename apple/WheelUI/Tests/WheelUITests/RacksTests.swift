import Foundation
import SwiftUI
import Testing
@testable import WheelUI

struct RacksTests {
    /// Every `| \`token\` | \`#RRGGBB\` |` row of HANDOFF.md §3's colour table, keyed by token name.
    static func handoffColours() throws -> [String: UInt32] {
        let url = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
            .appending(path: "docs/racks-redesign/HANDOFF.md")
        let whole = try String(contentsOf: url, encoding: .utf8)
        let start = try #require(whole.range(of: "## 3. Design tokens"))
        let end = try #require(whole.range(of: "## 4. Components"))
        let text = whole[start.upperBound..<end.lowerBound]
        let row = #/^\| `([a-zA-Z.]+)` \| `#([0-9A-Fa-f]{6})` \|/#
        var out: [String: UInt32] = [:]
        let chip = #/^\| `codeChip\.text` / `\.bg` / `\.border` \| `#([0-9A-Fa-f]{6})` / `#([0-9A-Fa-f]{6})` / `#([0-9A-Fa-f]{6})` \|/#
        let syntax = #/(keyword|type|string|comment|number|property) `#([0-9A-Fa-f]{6})`/#
        for line in text.split(separator: "\n").map(String.init) {
            if let m = line.firstMatch(of: row) { out[String(m.1)] = UInt32(m.2, radix: 16) }
            if let m = line.firstMatch(of: chip) {
                out["codeChip.text"] = UInt32(m.1, radix: 16)
                out["codeChip.bg"] = UInt32(m.2, radix: 16)
                out["codeChip.border"] = UInt32(m.3, radix: 16)
            }
            if line.hasPrefix("Syntax (editor)") {
                for m in line.matches(of: syntax) { out["syntax.\(m.1)"] = UInt32(m.2, radix: 16) }
            }
        }
        return out
    }

    @Test func everyHandoffColourIsATokenWithItsValue() throws {
        let handoff = try Self.handoffColours()
        #expect(handoff.count >= 30)
        let tokens = Dictionary(uniqueKeysWithValues: Racks.Tone.allCases.map { ($0.rawValue, $0.hex) })
        for (name, hex) in handoff {
            #expect(tokens[name] == hex, "\(name): handoff #\(String(hex, radix: 16)), token \(tokens[name].map { String($0, radix: 16) } ?? "missing")")
        }
    }

    @Test func monoRolesAreTerminalToolAndCode() {
        #expect(Racks.TypeRole.allCases.filter(\.mono) == [.monoInline, .terminal, .toolOutput])
    }

    @Test func largeIsTheHandoffSize() {
        for role in Racks.TypeRole.allCases {
            #expect(role.size(at: .large) == role.size)
        }
    }

    #if canImport(UIKit)
    @Test func chatBodyLinesAre26ApartAtLarge() {
        let natural = UIFont.systemFont(ofSize: 17).lineHeight
        #expect(abs(natural + Racks.TypeRole.chatBody.lineSpacing(at: .large) - 26) < 0.01)
        #expect(Racks.TypeRole.rowTitle.lineSpacing(at: .large) == 0)
    }

    @Test func sizesGrowWithDynamicType() {
        for role in Racks.TypeRole.allCases {
            #expect(role.size(at: .accessibility3) > role.size, "\(role)")
            #expect(role.size(at: .xSmall) < role.size, "\(role)")
        }
    }
    #endif
}
