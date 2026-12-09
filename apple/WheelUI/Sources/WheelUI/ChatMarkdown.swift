import SwiftUI
import Textual
import WheelKit

/// A Markdown document drawn the way the chat draws a reply: the same paragraph, heading, list, quote,
/// inline-code and code-block styles, from the `chat.*` settings in `look`. A Files pane shows a `.md`
/// file with it.
public struct ChatMarkdown: View {
    let markdown: String
    let look: ChatAppearance

    public init(markdown: String, look: ChatAppearance) {
        self.markdown = markdown
        self.look = look
    }

    public var body: some View {
        ScrollView {
            StructuredText(markdown: markdown)
                .font(look.body)
                .chatMarkdownStyle(look, agent: "", settled: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(16)
        }
        .environment(\.chatAppearance, look)
    }
}
