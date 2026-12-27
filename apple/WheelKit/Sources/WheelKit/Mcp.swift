import Foundation
import WheelChat

/// An MCP tool call a request asks for, as wheeld sends it. `WheelChat.mcpCard` reads it into words.
public struct PermMcp: Codable, Sendable, Equatable {
    public struct Arg: Codable, Sendable, Equatable {
        public let name: String
        public let value: String
        public let kind: String
        public let cut: UInt64?
        public let nameCut: UInt64?

        private enum CodingKeys: String, CodingKey {
            case name, value, kind, cut
            case nameCut = "name_cut"
        }
    }

    public let server: String
    public let tool: String
    public let displayName: String?
    public let host: String?
    public let scope: String?
    public let command: Bool?
    public let readOnly: Bool?
    public let args: [Arg]?
    public let moreArgs: UInt64?
    public let icon: String?

    private enum CodingKeys: String, CodingKey {
        case server, tool, host, scope, command, args, icon
        case displayName = "display_name"
        case readOnly = "read_only"
        case moreArgs = "more_args"
    }
}

extension PermInfo {
    /// The card of an MCP request, in the words both apps share; nil for any other request.
    /// `machine` names wheeld's machine.
    public func mcpCard(machine: String) -> McpCard? {
        guard let mcp, !options.contains(where: { $0.kind == "answer" }),
              let json = try? JSONEncoder().encode(mcp) else { return nil }
        return WheelChat.mcpCard(json: String(decoding: json, as: UTF8.self), machine: machine)
    }

    /// The title in one line: an MCP call's words, else the title as sent.
    public var shownTitle: String { requestTitle(title: title) }
}
