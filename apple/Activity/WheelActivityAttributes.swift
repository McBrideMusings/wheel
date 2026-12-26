import ActivityKit
import AppIntents
import Foundation

/// One wheeld session's Live Activity (wheel-zpa4.2.9). wheeld starts, updates and ends it by push
/// (`daemon/src/activity.rs`): the type's name is what its push-to-start names, and every property
/// name is a JSON key it sends.
struct WheelActivityAttributes: ActivityAttributes {
    /// The wheeld's id (`status.host.id`): session and request ids are its own.
    let server: String
    let session: String

    struct ContentState: Codable, Hashable {
        /// The session's name.
        var name: String
        var agents: [Agent]
        /// The first permission request waiting in the session.
        var permission: Permission?
    }

    struct Agent: Codable, Hashable {
        let pane: String
        /// The space's name.
        let space: String
        /// The pane's name.
        let name: String
        /// `claude`, `codex`, … for the agent logo; none for a terminal.
        let harness: String?
        /// `working` or `needs_you`.
        let state: String

        var waiting: Bool { state == "needs_you" }
    }

    struct Permission: Codable, Hashable {
        let id: String
        let space: String
        let title: String
        /// Deny and Allow answer it; a question the agent asked is answered in the app.
        let answerable: Bool
    }
}

/// The island's Deny and Allow. A `LiveActivityIntent` runs in the app's process, where the
/// app's connection to that wheeld sends `perm_answer`.
struct AnswerPermissionIntent: LiveActivityIntent {
    static let title: LocalizedStringResource = "Answer a permission request"
    static let isDiscoverable = false
    /// Allow lets an agent run a command on the server, so a locked phone asks for Face ID or the
    /// passcode before the answer is sent.
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresAuthentication

    @Parameter(title: "Server") var server: String
    @Parameter(title: "Request") var request: String
    @Parameter(title: "Allow") var allow: Bool

    init() {}

    init(server: String, request: String, allow: Bool) {
        self.server = server
        self.request = request
        self.allow = allow
    }

    func perform() async throws -> some IntentResult {
        await PermissionAnswers.answer(server: server, request: request, allow: allow)
        return .result()
    }
}

/// Where the app answers a request from the island; the widget extension never sets it, since a
/// `LiveActivityIntent` performs in the app.
@MainActor
enum PermissionAnswers {
    static var handler: ((_ server: String, _ request: String, _ allow: Bool) async -> Void)?

    static func answer(server: String, request: String, allow: Bool) async {
        await handler?(server, request, allow)
    }
}
