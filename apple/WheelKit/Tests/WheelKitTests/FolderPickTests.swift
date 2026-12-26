import Testing
@testable import WheelKit

struct FolderPickTests {
    private let recents = [RecentDir(dir: "/Users/a/Work/poker", openedMs: 1), RecentDir(dir: "/Users/a/Projects/wheel", openedMs: 2)]
    private let listings = ["~/Projects": CommandPalette.Listing(dirs: [DirEntry(name: "wheel", path: "/Users/a/Projects/wheel")], error: nil),
                            "~/nope": CommandPalette.Listing(dirs: [], error: "no folder")]

    private func pick(_ query: String) -> FolderPick {
        FolderPick.of(spaces: [], recents: recents, roots: [], listings: listings, query: query)
    }

    @Test func nothingTypedListsRecentsNewestLast() {
        #expect(pick("") == FolderPick(folders: ["/Users/a/Work/poker", "/Users/a/Projects/wheel"]))
    }

    @Test func aTypedPathListsItsSubfoldersAndOffersItself() {
        #expect(pick("~/Projects/") == FolderPick(folders: ["/Users/a/Projects/wheel"], use: "~/Projects"))
        #expect(pick("~/Projects/whe").use == nil)
        #expect(pick("~/nope/") == FolderPick(missing: "~/nope/"))
    }

    @Test func aNameNarrows() {
        #expect(pick("poke").folders == ["/Users/a/Work/poker"])
    }

    @Test func upAndTilde() {
        #expect(FolderPick.up(from: "~/Projects/wheel") == "~/Projects/")
        #expect(FolderPick.up(from: "~") == nil)
        #expect(FolderPick.tilde("/Users/a/Projects") == "~/Projects")
        #expect(FolderPick.tilde("/home/a") == "~")
        #expect(FolderPick.tilde("/tmp/x") == "/tmp/x")
    }
}
