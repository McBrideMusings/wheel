import ActivityKit
import Foundation

/// The phone's side of a session's Live Activity (wheel-zpa4.2.9): wheeld starts, updates and ends
/// each one by push, so the app only hands it the tokens Apple issues and answers the island's Deny
/// and Allow.
@MainActor
final class LiveActivities {
    static let shared = LiveActivities()

    private var started = false
    /// The activities whose token is being followed, by activity id.
    private var followed: Set<String> = []

    func start(servers: ServerList) {
        guard !started else { return }
        started = true
        PermissionAnswers.handler = { server, request, allow in
            await servers.answer(server: server, request: request, allow: allow)
        }
        Log.info("live activities \(ActivityAuthorizationInfo().areActivitiesEnabled ? "enabled" : "turned off in Settings")")
        Task {
            for await data in Activity<WheelActivityAttributes>.pushToStartTokenUpdates {
                Log.info("live activity push-to-start token received (\(data.count) bytes)")
                servers.activityStartToken(Self.hex(data))
            }
        }
        Task {
            for await activity in Activity<WheelActivityAttributes>.activityUpdates {
                follow(activity, servers: servers)
            }
        }
        for activity in Activity<WheelActivityAttributes>.activities {
            follow(activity, servers: servers)
        }
        #if DEBUG
        // A check shows the widget's views without Apple's push service, which a simulator has no
        // key for: `WHEEL_ACTIVITY_DEMO` is a `content-state` as wheeld sends it.
        if let demo = ProcessInfo.processInfo.environment["WHEEL_ACTIVITY_DEMO"] {
            showDemo(demo)
        }
        #endif
    }

    #if DEBUG
    private func showDemo(_ json: String) {
        do {
            let state = try JSONDecoder().decode(WheelActivityAttributes.ContentState.self, from: Data(json.utf8))
            let activity = try Activity.request(
                attributes: WheelActivityAttributes(server: "demo", session: "demo"),
                content: .init(state: state, staleDate: nil)
            )
            Log.info("live activity demo \(activity.id): \(state.agents.count) agents, permission \(state.permission?.id ?? "none")")
            // An alerting update opens the Dynamic Island expanded, as wheeld's push of a request does.
            let id = activity.id
            Task.detached {
                try? await Task.sleep(for: .seconds(3))
                await Self.alert(id: id, state: state)
                await MainActor.run { Log.info("live activity demo alerted") }
            }
        } catch {
            Log.info("live activity demo failed: \(error)")
        }
    }

    private nonisolated static func alert(id: String, state: WheelActivityAttributes.ContentState) async {
        guard let activity = Activity<WheelActivityAttributes>.activities.first(where: { $0.id == id }) else { return }
        await activity.update(
            .init(state: state, staleDate: nil),
            alertConfiguration: AlertConfiguration(title: "\(state.name)", body: "\(state.permission?.title ?? "")", sound: .default)
        )
    }
    #endif

    private func follow(_ activity: Activity<WheelActivityAttributes>, servers: ServerList) {
        guard followed.insert(activity.id).inserted else { return }
        let attributes = activity.attributes
        let id = activity.id
        Log.info("live activity \(id) for session \(attributes.session) on server \(attributes.server)")
        // A session has one activity: another for it (a start wheeld sent again after a restart)
        // replaces it, so the older one ends here, where its token is still known.
        let older = Activity<WheelActivityAttributes>.activities
            .filter { $0.id != id && $0.attributes.server == attributes.server && $0.attributes.session == attributes.session }
            .map(\.id)
        for old in older {
            Log.info("live activity \(old) replaced by \(id); ending it")
            Task.detached { await Self.end(id: old) }
        }
        Task {
            var last: String?
            for await data in activity.pushTokenUpdates {
                let token = Self.hex(data)
                last = token
                servers.activityToken(token, server: attributes.server, session: attributes.session)
            }
            // The activity ended: its token goes, so a reconnect never registers it again.
            if let last { servers.activityEnded(token: last, server: attributes.server, session: attributes.session) }
            followed.remove(id)
        }
    }

    private nonisolated static func end(id: String) async {
        guard let activity = Activity<WheelActivityAttributes>.activities.first(where: { $0.id == id }) else { return }
        await activity.end(nil, dismissalPolicy: .immediate)
    }

    private static func hex(_ data: Data) -> String {
        data.map { String(format: "%02x", $0) }.joined()
    }
}
