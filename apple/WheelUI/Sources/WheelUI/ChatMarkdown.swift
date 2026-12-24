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
            StructuredText(markdown, look: look)
                .font(look.body)
                .chatMarkdownStyle(look, agent: "", settled: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(16)
        }
        .environment(\.chatAppearance, look)
    }
}

/// The shared sample reply, one of every element a chat draws, in the type `look` sets: the preview
/// beside the chat settings. Its picture is drawn here, and nothing in it leads anywhere.
public struct ChatSampleView: View {
    let look: ChatAppearance

    public init(look: ChatAppearance) {
        self.look = look
    }

    public var body: some View {
        let rich = ChatRich.prepare(replyMarkdown(markdown: chatSample(), draft: ""))
        StructuredText(rich.markdown, syntax: rich.syntax, look: look)
            .font(look.body)
            .foregroundStyle(look.textShade)
            .chatMarkdownStyle(look, agent: "", settled: true)
            .textual.imageAttachmentLoader(SamplePictureLoader(maxHeight: look.imageMaxHeight))
            .textual.emojiAttachmentLoader(ReplyMarkLoader(side: (look.size * 0.85).rounded()))
            .frame(maxWidth: .infinity, alignment: .leading)
            .environment(\.chatAppearance, look)
            .environment(\.openURL, OpenURLAction { _ in .handled })
    }
}

/// The sample's one picture, drawn rather than fetched.
private struct SamplePictureLoader: AttachmentLoader {
    let maxHeight: Double

    func attachment(for url: URL, text: String, environment: ColorEnvironmentValues) async throws -> ChatImageAttachment {
        let size = CGSize(width: 320, height: 140)
        let data = await MainActor.run {
            let renderer = ImageRenderer(content: ZStack(alignment: .bottom) {
                Color(red: 0.17, green: 0.20, blue: 0.25)
                Circle().fill(Color(red: 0.91, green: 0.76, blue: 0.41)).frame(width: 36, height: 36).offset(x: 90, y: -80)
                Ellipse().fill(Color(red: 0.44, green: 0.56, blue: 0.45)).frame(width: 360, height: 120).offset(y: 60)
            }.frame(width: size.width, height: size.height).clipped())
            renderer.scale = 2
            #if os(macOS)
            return renderer.nsImage?.tiffRepresentation
            #else
            return renderer.uiImage?.pngData()
            #endif
        }
        let content: ChatImageAttachment.Content = data.map { .image($0, width: Int(size.width), height: Int(size.height)) } ?? .failed("Cannot read the image")
        return ChatImageAttachment(id: "sample-picture", content: content, maxHeight: maxHeight, open: ChatImageOpen {})
    }
}
