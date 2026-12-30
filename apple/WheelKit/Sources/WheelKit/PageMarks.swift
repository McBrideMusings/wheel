/// The reload marks of a wheeld's pages, and which of them this client has yet to act on. wheeld moves a page's mark each
/// time it tells the page to reload and lists every mark in `status`, so a reload sent while the phone could not act
/// (suspended, disconnected, wheeld restarting) is found by comparing. Views opened later load what is there now, so one
/// record per page covers every view of it: each held view was loaded at the mark acted on, or after it.
public struct PageMarks {
    private var acted: [String: UInt64] = [:]

    public init() {}

    /// `pane_reload` told `page` to reload and moved its mark to `mark`: whether that is news. 0 comes from a wheeld that
    /// keeps no marks, whose every `pane_reload` is.
    public mutating func told(_ page: String, mark: UInt64) -> Bool {
        if mark == 0 { return true }
        return acted.updateValue(mark, forKey: page) != mark
    }

    /// `status` listed every mark: the pages whose mark is not the one last acted on. A view held of one is older than its
    /// files. One that lists none comes from a wheeld that keeps none, or that told no page to reload. `source` names the
    /// pane a mirror shows: wheeld gives a mirror its source's mark, and one made since the source was acted on, so never
    /// told itself, loaded what was there then.
    public mutating func listed(_ marks: [String: UInt64], source: (String) -> String? = { _ in nil }) -> Set<String> {
        let acted = acted
        let behind = marks.filter { page, mark in (acted[page] ?? source(page).flatMap { acted[$0] }) != mark }
        self.acted.merge(behind) { $1 }
        return Set(behind.keys)
    }
}
