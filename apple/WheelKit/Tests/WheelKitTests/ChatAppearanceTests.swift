import Foundation
import Testing
@testable import WheelKit

@Suite struct ChatAppearanceTests {
    @Test func readsResolvedValuesAndTheirKinds() throws {
        let json = """
        [{"key":"chat.font.size","value":"17","origin":"project","default":"13","help":"h","kind":"int","min":10,"max":22},
         {"key":"chat.density","value":"compact","origin":"machine","default":"comfortable","help":"h","kind":"choice","choices":["compact","comfortable","spacious"]},
         {"key":"chat.max_width","value":"680","origin":"machine","default":"none","help":"h","kind":"choice","choices":["none","680"]},
         {"key":"chat.font.family","value":"serif","origin":"default","default":"system","help":"h","kind":"choice"}]
        """
        let list = try JSONDecoder().decode([SettingInfo].self, from: Data(json.utf8))
        #expect(list[0].kind == .int && list[0].min == 10 && list[0].max == 22)
        #expect(list[1].choices == ["compact", "comfortable", "spacious"])
        let look = ChatAppearance(settings: list)
        #expect(look.size == 17)
        #expect(look.density == .compact && look.turnGap == 14)
        #expect(look.maxWidth == 680)
        #expect(look.family == .serif)
        #expect(look.lineHeight == 1.625)
    }

    @Test func aBlockGapAddsTheLineSpacingAStylesheetSplitsAroundEachLineBox() {
        let look = ChatAppearance.standard
        // 14 pt at 1.625: 5.95 pt of line spacing, so 14 pt between paragraphs is 19.95 pt between
        // the last line's text and the next paragraph's, as Codex's stylesheet draws it.
        #expect(abs(look.lineSpacing(for: look.size) - 5.95) < 0.001)
        #expect(abs(look.blockGap(look.paragraphSpacing) - 19.95) < 0.001)
        #expect(abs(look.blockGap(0) - 5.95) < 0.001)
    }

    @Test func noneMeansFullWidthAndAnEmptyListMeansTheDefaults() {
        let none = SettingInfo(key: "chat.max_width", value: "none", origin: .default, default: "none", help: "")
        #expect(ChatAppearance(settings: [none]).maxWidth == nil)
        #expect(ChatAppearance(settings: []) == .standard)
    }

    @Test func readsTheBoldAndTextKeys() {
        func set(_ key: String, _ value: String) -> SettingInfo {
            SettingInfo(key: key, value: value, origin: .machine, default: "", help: "")
        }
        let look = ChatAppearance(settings: [set("chat.bold.weight", "600"), set("chat.bold.color", "accent"), set("chat.text.color", "strong")])
        #expect(look.boldWeight == 600 && look.boldColor == .accent && look.textColor == .strong)
        #expect(ChatAppearance.standard.boldWeight == 700)
    }

    @Test func readsTheQuoteAndCodeKeys() {
        func set(_ key: String, _ value: String) -> SettingInfo {
            SettingInfo(key: key, value: value, origin: .machine, default: "", help: "")
        }
        let look = ChatAppearance(settings: [
            set("chat.quote.style", "italic"), set("code.theme", "solarized"), set("code.font", "courier-new"),
            set("code.size", "15"), set("code.wrap", "wrap"), set("code.line_numbers", "true"),
            set("code.inline", "tint"), set("code.block.border", "false"), set("code.block.spacing", "9"),
            set("chat.list.spacing", "4"), set("chat.list.bullet", "hanging"), set("chat.message.style", "accent"),
        ])
        #expect(!look.codeBlockBorder && look.codeBlockSpacing == 9)
        #expect(look.listSpacing == 4 && look.listBullet == .hanging && look.messageStyle == .accent)
        let standard = ChatAppearance.standard
        #expect(standard.codeBlockBorder && standard.codeBlockSpacing == 18 && standard.listSpacing == 0)
        #expect(standard.listBullet == .inset && standard.messageStyle == .wash)
        #expect(look.quoteStyle == .italic && look.codeTheme == .solarized && look.codeFont == .courierNew)
        #expect(look.codeSize == 15 && look.codeWrap == .wrap && look.lineNumbers)
        #expect(look.inlineCode == .tint && ChatAppearance.standard.inlineCode == .box)
        #expect(ChatAppearance.standard.quoteStyle == .bar && ChatAppearance.standard.codeTheme == .wheelMuted)
    }
}

@Suite struct EditsShownTests {
    @Test func theSettingSetsHowManyFilesTheCardLists() {
        #expect(ChatAppearance.standard.layout.editsShown == 3)
        let set = SettingInfo(key: "chat.edits.shown", value: "1", origin: .machine, default: "3", help: "")
        #expect(ChatAppearance(settings: [set]).layout.editsShown == 1)
    }
}

@Suite struct AgentHomeTests {
    @Test func theFooterShowsTheDirectoryRelativeToTheHomeFolder() {
        let mine = NSHomeDirectory()
        #expect(AgentFooter(directory: mine + "/Projects/wheel").shownDirectory == "~/Projects/wheel")
        #expect(AgentFooter(directory: mine).shownDirectory == "~")
        #expect(AgentFooter(directory: "/srv/app").shownDirectory == "/srv/app")
        #expect(AgentFooter(directory: mine + "x/y").shownDirectory == mine + "x/y")
    }
    @Test func footerItemsDefaultToTheCodingSetAndReadTheSettingInOrder() {
        #expect(ChatAppearance.standard.footerItems == ["context", "background", "directory", "branch", "changes", "profile", "billing"])
        let set = SettingInfo(key: "chat.footer.items", value: "branch, directory", origin: .machine, default: "", help: "")
        #expect(ChatAppearance(settings: [set]).footerItems == ["branch", "directory"])
        let none = SettingInfo(key: "chat.footer.items", value: "", origin: .machine, default: "", help: "")
        #expect(ChatAppearance(settings: [none]).footerItems.isEmpty)
    }

    @Test func theShownHomeIsTheSettingElseTheAgentsDefault() {
        let set = AgentInfo(name: "claude", command: "claude", home: "~/.claude-work", found: true)
        let unset = AgentInfo(name: "claude", command: "claude", home: "", found: true)
        #expect(AgentInfo.shownHome(of: "claude", in: [set]) == "~/.claude-work")
        let absolute = AgentInfo(name: "claude", command: "claude", home: NSHomeDirectory() + "/.claude-work", found: true)
        #expect(AgentInfo.shownHome(of: "claude", in: [absolute]) == "~/.claude-work")
        #expect(AgentInfo.shownHome(of: "claude", in: [unset]) == "~/.claude")
        #expect(AgentInfo.shownHome(of: "claude", in: []) == "~/.claude")
        #expect(AgentInfo.homeVariable(of: "codex") == "CODEX_HOME")
    }

    @Test func aPanesOwnHomeBeatsTheSettingAndTheDefault() {
        let set = AgentInfo(name: "claude", command: "claude", home: "~/.claude", found: true)
        #expect(AgentInfo.shownHome(own: NSHomeDirectory() + "/.claude-work", of: "claude", in: [set]) == "~/.claude-work")
        #expect(AgentInfo.shownHome(own: "/srv/claude", of: "claude", in: [set]) == "/srv/claude")
        #expect(AgentInfo.shownHome(own: nil, of: "claude", in: [set]) == "~/.claude")
        #expect(AgentInfo.shownHome(own: "", of: "codex", in: []) == "~/.codex")
    }
}

@Suite struct SettingsTomlTests {
    @Test func groupsKeysIntoTablesAndQuotesOnlyWords() {
        func info(_ key: String, _ kind: SettingKind) -> SettingInfo {
            SettingInfo(key: key, value: "", origin: .default, default: "", help: "", kind: kind)
        }
        let text = SettingsToml.render([
            (info("chat.font.family", .choice), "serif"),
            (info("chat.font.size", .int), "17"),
            (info("chat.timestamps", .bool), "true"),
            (info("code.wrap", .choice), "wrap"),
        ])
        #expect(text == "[chat.font]\nfamily = \"serif\"\nsize = 17\n\n[chat]\ntimestamps = true\n\n[code]\nwrap = \"wrap\"")
    }

    @Test func interfaceTypeReadsItsKeysAndStepsFromFourteen() {
        #expect(InterfaceType().typeSteps == 0)
        let list = [("interface.font.size", "16"), ("interface.font.family", "serif")].map { key, value in
            SettingInfo(key: key, value: value, origin: .machine, default: "", help: "")
        }
        let type = InterfaceType(settings: list)
        #expect(type.typeSteps == 2)
        #expect(type.family == "serif")
    }
}
