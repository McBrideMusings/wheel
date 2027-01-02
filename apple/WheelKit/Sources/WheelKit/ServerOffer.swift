/// What the connected wheeld offers, from its `status` (ADR-0050): its compatibility level and
/// the op of every client message it handles. A client connects only at its own level and sends
/// only ops the server listed; a feature that needs an op asks `has` and hides or disables itself
/// when the server lacks it. `proto/src/ops.rs` is the server's side.
public struct ServerOffer: Equatable, Sendable {
    /// This app's compatibility level: `COMPAT` in `proto/src/ops.rs`; change both together.
    public static let clientCompat: UInt32 = 16

    /// 0 from a server that predates levels.
    public var compat: UInt32
    /// The server's `PROTOCOL_VERSION`, for logs; nothing is decided from it.
    public var protocolVersion: UInt32
    public var ops: Set<String>
    /// The ops wheeld calls traffic (`QUIET_OPS` in `proto/src/ops.rs`, sent in `status`): a request
    /// of one is logged to Loki only when it fails. Empty from a wheeld that predates the list.
    public var quietOps: Set<String>

    public init(compat: UInt32, protocolVersion: UInt32, ops: Set<String>, quietOps: Set<String> = []) {
        self.compat = compat
        self.protocolVersion = protocolVersion
        self.ops = ops
        self.quietOps = quietOps
    }

    /// Nothing offered: before a server answered.
    public static let none = ServerOffer(compat: 0, protocolVersion: 0, ops: [])

    public func has(_ op: String) -> Bool { ops.contains(op) }

    /// Every op this app's `ClientMsg` sends; ProtocolTests holds it to the encoder's op names.
    public static let known: Set<String> = [
        "activity_register", "agent_attach", "agent_cancel", "agent_clear_queue", "agent_config_set",
        "agent_conversation_history", "agent_conversation_ls", "agent_conversation_new",
        "agent_conversation_resume", "agent_detach", "agent_fork", "agent_homes", "agent_notice_dismiss",
        "agent_send", "agent_send_now", "agent_unsend", "agent_voice", "artifact_ls", "bookmark_ls", "builtin_install",
        "builtin_ls", "builtin_remove", "builtin_update", "client_ls", "device_list", "device_revoke",
        "diagram", "dir_list", "dir_roots", "feed_ended", "feed_offer_phone", "feed_subscribe", "feed_unsubscribe", "file_peek",
        "focus", "fs_list", "fs_set_root", "fs_watch", "guidance_ls", "guidance_path", "inspected", "lease_claim", "lease_release",
        "page_unwatch", "page_watch", "pairing_cancel", "pairing_issue", "pane_browser_open", "pane_change_dir", "pane_close",
        "pane_console", "pane_home", "pane_info", "pane_move", "pane_open", "pane_reload", "pane_run", "pane_running",
        "pane_set_dir", "pane_set_kind", "pane_set_site", "pane_split", "pane_start", "pane_swap", "pane_view", "panes_dirty",
        "perm_answer", "plugin_action", "plugin_embed", "plugin_ls", "plugin_source", "plugin_stream", "preset", "proc_stop",
        "push_register", "remote_info", "render_offer", "render_refused",
        "session_close", "session_move", "session_new", "session_rename", "session_reorder", "setting_set",
        "setting_unset", "settings_file_ensure", "settings_ls", "space_close", "space_create", "space_procs",
        "dir_recent", "space_rename", "split_ratio", "status", "svg_image", "task_output", "task_stop",
        "term_close", "term_detach", "term_open", "term_resize", "title_button_ls",
        "title_button_press", "usage", "view", "window_answer", "window_offer",
    ]

    /// The ops this app sends that the server did not list, sorted: a server older than this app
    /// lacks them and serves everything else (ADR-0050). Empty before a server answered.
    public var lacks: [String] { ops.isEmpty ? [] : Self.known.subtracting(ops).sorted() }

    /// Why this app cannot talk to the server at all, naming which side is behind; nil when the
    /// levels match.
    public var mismatch: String? {
        if compat == Self.clientCompat { return nil }
        if compat < Self.clientCompat {
            return "This Wheel needs a newer wheeld: wheeld is at compatibility level \(compat), this Wheel needs \(Self.clientCompat). Restart wheeld."
        }
        return "This wheeld is newer than this Wheel: wheeld is at compatibility level \(compat), this Wheel at \(Self.clientCompat). Install the Wheel that matches it."
    }
}
