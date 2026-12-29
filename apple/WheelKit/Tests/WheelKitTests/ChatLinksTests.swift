import Foundation
import Testing
@testable import WheelKit

@Suite struct ChatLinksTests {
    /// Every file exists at its own path with a `/r/` prefix; pane p1958 exists.
    private let knowledge = ChatLinkKnowledge(
        file: { path in
            path.hasSuffix("nope.swift") ? .missing : path.hasSuffix("pending.swift") ? .unknown
                : .found(path.hasPrefix("/") || path.hasPrefix("~") ? path : "/r/\(path)")
        },
        identity: { $0 == "p1958" ? ChatLinkIdentity(chip: "p1958 · Claude", place: .pane("p1958")) : nil },
        artifact: { $0 == "dash" })

    /// The settings a client holds with wheeld's default `chat.links.patterns`.
    private static func withIds() -> ChatLinkSettings {
        var settings = ChatLinkSettings()
        settings.patterns = ChatLinkPattern.parse(#"[{"match":"\\b[psw]\\d+\\b","action":"lookup"}]"#)
        return settings
    }

    private func rewrite(_ s: String, _ settings: ChatLinkSettings = withIds()) -> String {
        ChatLinks.rewrite(s, settings: settings, knowledge: knowledge)
    }

    @Test func linksAnExistingPathWithItsLineAndLeavesAMissingOneAlone() {
        let out = rewrite("See RowView.swift:160 and nope.swift:3, also pending.swift.")
        #expect(out == "See [RowView.swift:160](wheel-link://file?path=/r/RowView.swift&line=160) and nope.swift:3, also pending.swift.")
    }

    @Test func aHomePathShowsItsNameOrItsFullPath() {
        let name = rewrite("Read ~/Projects/wheel/DESIGN.md.")
        #expect(name == "Read [DESIGN.md](wheel-link://file?path=~/Projects/wheel/DESIGN.md).")
        var full = ChatLinkSettings()
        full.fileLabel = .full
        #expect(rewrite("Read ~/Projects/wheel/DESIGN.md.", full) == "Read [\\~/Projects/wheel/DESIGN.md](wheel-link://file?path=~/Projects/wheel/DESIGN.md).")
    }

    @Test func filesOffLeavesPathsAsText() {
        var off = ChatLinkSettings()
        off.files = .off
        #expect(rewrite("See RowView.swift:160", off) == "See RowView.swift:160")
    }

    @Test func aPathThatIsAWholeCodeSpanStaysCode() {
        #expect(rewrite("Edit `a/b.swift:7` now") == "Edit [`b.swift:7`](wheel-link://file?path=/r/a/b.swift&line=7) now")
        #expect(rewrite("Run `swift build a.b` now") == "Run `swift build a.b` now")
    }

    @Test func codeFencesAndExistingLinksAreLeftAlone() {
        let source = "```\nRowView.swift:1\n```\n[RowView.swift](https://x.test/a.swift) and <https://x.test/b>"
        #expect(rewrite(source) == source)
    }

    @Test func paneIdsLinkOnlyWhenThePaneExists() {
        #expect(rewrite("Look at p1958 and p99999.") == "Look at [p1958 · Claude](wheel-link://pane?id=p1958) and p99999.")
        var off = ChatLinkSettings()
        off.patterns = []
        #expect(rewrite("Look at p1958", off) == "Look at p1958")
    }

    @Test func spaceAndAgentIdsLinkToWhatTheyName() throws {
        let knows = ChatLinkKnowledge(identity: {
            switch $0 {
            case "s4": ChatLinkIdentity(chip: "s4 · Work", place: .space("s4"))
            case "w7": ChatLinkIdentity(chip: "w7 · Claude", place: .pane("p9"))
            default: nil
            }
        })
        let out = ChatLinks.rewrite("s4, w7 and s5", settings: Self.withIds(), knowledge: knows)
        #expect(out == "[s4 · Work](wheel-link://space?id=s4), [w7 · Claude](wheel-link://pane?id=p9) and s5")
        #expect(ChatLinkAction(url: URL(string: "wheel-link://space?id=s4")!) == .space("s4"))
    }

    @Test func anIdInsideAPathOrAnAddressIsNotOne() {
        for text in ["s3://bucket", "w3.org", "a-p3", "p3@host", "src/p3"] {
            #expect(ChatLinks.matches(in: text, settings: Self.withIds()).allSatisfy {
                if case .id = $0.target { false } else { true }
            }, "\(text)")
        }
    }

    @Test func webLinksAndArtifactNamesLink() {
        #expect(rewrite("Open https://example.com/a.txt.") == "Open [https://example.com/a.txt](https://example.com/a.txt).")
        #expect(rewrite("Open artifact dash, not artifact other.") == "Open [artifact dash](wheel-link://artifact?name=dash), not artifact other.")
    }

    @Test func wordsThatAreNotPathsAreNotAsked() {
        let targets = ChatLinks.targets(in: "1.5 times, e.g. this, and/or v2.0 or a.md plus src/x.rs twice src/x.rs", settings: ChatLinkSettings())
        #expect(targets == [.file(path: "and/or", line: nil), .file(path: "src/x.rs", line: nil)])
    }

    @Test func aClickReadsBackWhatTheLinkNamed() throws {
        let link = try #require(URL(string: "wheel-link://file?path=/r/a%20b.swift&line=9"))
        #expect(ChatLinkAction(url: link) == .file(path: "/r/a b.swift", line: 9))
        #expect(ChatLinkAction(url: URL(string: "wheel-link://pane?id=p7")!) == .pane("p7"))
        #expect(ChatLinkAction(url: URL(string: "https://example.com/x")!) == .web("https://example.com/x"))
        #expect(ChatLinkAction(url: URL(string: "mailto:a@b.c")!) == nil)
    }

    @Test func aLongerFenceIsNotClosedByAShorterOne() {
        let source = "````\n```\nRowView.swift:1\n````\nRowView.swift:2"
        #expect(rewrite(source) == "````\n```\nRowView.swift:1\n````\n[RowView.swift:2](wheel-link://file?path=/r/RowView.swift&line=2)")
    }

    @Test func theLabelIsTheNameTheReplyWrote() {
        let symlinked = ChatLinkKnowledge(file: { _ in .found("/r/v3-2026.log") })
        let out = ChatLinks.rewrite("See a/current.log", settings: ChatLinkSettings(), knowledge: symlinked)
        #expect(out == "See [current.log](wheel-link://file?path=/r/v3-2026.log)")
    }

    @Test func oneReplyAsksAboutAtMostTheCapOfDistinctFiles() {
        let paths = (1...40).map { "dir/f\($0).txt" }
        let targets = ChatLinks.targets(in: paths.joined(separator: "\n\n"), settings: ChatLinkSettings())
        #expect(targets.count == ChatLinks.maxFileProbes)
    }

    @Test func aFilePathOpensInAPaneUnlessTheSettingIsOff() {
        #expect(ChatLinkSettings().files == .pane)
        var off = ChatLinkSettings()
        off.files = .off
        #expect(ChatLinks.matches(in: "see src/main.rs", settings: off).isEmpty)
        #expect(ChatLinks.matches(in: "see src/main.rs", settings: ChatLinkSettings()).count == 1)
    }

    @Test func readsTheLinkSettings() {
        let list = [
            SettingInfo(key: "chat.links.files", value: "off", origin: .default, default: "pane", help: ""),
            SettingInfo(key: "chat.links.file_label", value: "full", origin: .default, default: "name", help: ""),
            SettingInfo(key: "links.open", value: "os", origin: .default, default: "wheel", help: ""),
        ]
        let links = ChatAppearance(settings: list).links
        #expect(links.files == .off && links.fileLabel == .full && links.open == .os)
    }

    @Test func linkLookDefaultsToUnderlinedInTheLinkColour() {
        let links = ChatAppearance(settings: []).links
        #expect(links.underline && links.color == .text)
    }

    @Test func readsTheLinkUnderlineAndColour() {
        let list = [
            SettingInfo(key: "chat.links.underline", value: "false", origin: .machine, default: "true", help: ""),
            SettingInfo(key: "chat.links.color", value: "text", origin: .machine, default: "link", help: ""),
        ]
        let links = ChatAppearance(settings: list).links
        #expect(!links.underline && links.color == .text)
        let bad = [SettingInfo(key: "chat.links.color", value: "pink", origin: .machine, default: "link", help: "")]
        #expect(ChatAppearance(settings: bad).links.color == .text)
    }

    private static let patternJSON = ##"[{"match":"wheel-[a-z0-9.]+","action":"run","command":"bd show $0"},{"match":"#(\\d+)","action":"open","url":"https://github.com/McBrideMusings/wheel/issues/$1"},{"match":"sha:(\\w+)","action":"copy","text":"$1"},{"match":"(","action":"copy"}]"##

    private func withPatterns() -> ChatLinkSettings {
        var settings = ChatLinkSettings()
        settings.patterns = ChatLinkPattern.parse(Self.patternJSON)
        return settings
    }

    @Test func aPatternEntryWhoseExpressionDoesNotCompileIsLeftOut() {
        #expect(withPatterns().patterns.count == 3)
    }

    @Test func aRunPatternLinksTheMatchToACommandWithTheMatchFilledIn() {
        let out = rewrite("See wheel-62v3 now", withPatterns())
        let link = out.firstMatch(of: /\((wheel-link:[^)]*)\)/)!.1
        #expect(out.hasPrefix("See [wheel-62v3](wheel-link://run?command=bd%20show%20wheel-62v3&key="))
        #expect(ChatLinkAction(url: URL(string: String(link))!) == .run("bd show wheel-62v3"))
        // A link the reply wrote itself carries no key and is no action.
        #expect(ChatLinkAction(url: URL(string: "wheel-link://run?command=rm%20-rf%20~")!) == nil)
        #expect(ChatLinkAction(url: URL(string: "wheel-link://copy?text=x&key=guess")!) == nil)
    }

    @Test func anOpenPatternLinksToTheUrlWithTheGroupFilledIn() {
        let out = rewrite("Fixed in #123.", withPatterns())
        #expect(out == "Fixed in [#123](https://github.com/McBrideMusings/wheel/issues/123).")
    }

    @Test func aCopyPatternCopiesItsTemplate() {
        let out = rewrite("at sha:abc123", withPatterns())
        let link = out.firstMatch(of: /\((wheel-link:[^)]*)\)/)!.1
        #expect(ChatLinkAction(url: URL(string: String(link))!) == .copy("abc123"))
    }

    @Test func aGroupWrittenIntoACommandIsQuotedAndIntoAUrlIsEncoded() {
        let run = ChatLinkPattern(match: "x=(.+)", action: .run(command: "echo $1"))!
        let open = ChatLinkPattern(match: "q=(.+)", action: .open(url: "https://example.com/?q=$1"))!
        var settings = ChatLinkSettings()
        settings.patterns = [run, open]
        let ns = "x=a b;rm it's" as NSString
        let found = run.regex.firstMatch(in: ns as String, range: NSRange(location: 0, length: ns.length))!
        #expect(run.resolved(found, in: ns) == .run(#"echo 'a b;rm it'\''s'"#))
        let ctl = "x=a\u{3}b\u{1b}" as NSString
        let foundC = run.regex.firstMatch(in: ctl as String, range: NSRange(location: 0, length: ctl.length))!
        #expect(run.resolved(foundC, in: ctl) == .run("echo ab"))
        let q = "q=a&b=c" as NSString
        let foundQ = open.regex.firstMatch(in: q as String, range: NSRange(location: 0, length: q.length))!
        #expect(open.resolved(foundQ, in: q) == .open("https://example.com/?q=a%26b%3Dc"))
    }

    @Test func aPatternWinsOverTheBuiltInLinkForTheSameText() {
        var settings = ChatLinkSettings()
        settings.patterns = [ChatLinkPattern(match: "p1958", action: .copy(text: "$0"))!]
        #expect(rewrite("Look at p1958", settings).contains("wheel-link://copy"))
    }

    @Test func readsThePatternsSetting() {
        let list = [SettingInfo(key: "chat.links.patterns", value: Self.patternJSON, origin: .project, default: "[]", help: "")]
        #expect(ChatAppearance(settings: list).links.patterns.count == 3)
    }
}
