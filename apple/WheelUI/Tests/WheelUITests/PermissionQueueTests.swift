import Foundation
import Testing
import WheelKit
@testable import WheelUI

@Suite struct PermissionQueueTests {
    private func perm(_ id: String, agent: String, toolCall: String?) throws -> PermInfo {
        var o: [String: Any] = ["id": id, "agent": agent, "title": "run", "options": []]
        if let toolCall { o["tool_call"] = toolCall }
        return try JSONDecoder().decode(PermInfo.self, from: JSONSerialization.data(withJSONObject: o))
    }

    @Test func anotherAgentsRequestNeverCountsInThisChat() throws {
        let perms = [
            try perm("p1", agent: "w2", toolCall: "t1"),
            try perm("p2", agent: "w1", toolCall: "t2"),
            try perm("p3", agent: "w2", toolCall: nil),
            try perm("p4", agent: "w1", toolCall: "t3"),
        ]
        #expect(PermissionQueue(agent: "w1", perms: perms) == PermissionQueue(waiting: ["t2", "t3"], places: ["t2": 1, "t3": 2], count: 2))
        #expect(PermissionQueue(agent: "w3", perms: perms) == PermissionQueue())
    }
}
