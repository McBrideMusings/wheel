import SwiftUI
import UIKit
import WheelKit

/// What a pane is, for every kind of pane: its tile and name over one card of the fields wheeld
/// lists, one line each. A tap on a row copies the whole value.
struct PaneInfoView: View {
    let title: String
    let kind: PaneKind?
    let fields: [InfoField]?

    /// The fields that read as the line under the name, not as values to copy.
    private static let summary = ["Program", "Place"]

    /// How many copies were made; each one restarts the tick.
    @State private var copies = 0
    /// The row whose icon reads as a tick, for 1.5 s after its copy, as a page's copy button does.
    @State private var copied: String?

    var body: some View {
        VStack(spacing: 24) {
            HStack(spacing: 14) {
                if let kind { PaneTile(kind).image(size: 48) }
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).font(.title3.weight(.semibold)).lineLimit(1)
                    if !subtitle.isEmpty {
                        Text(subtitle).font(.subheadline).foregroundStyle(.secondary).lineLimit(1)
                    }
                }
                Spacer(minLength: 0)
            }
            if let fields {
                card(fields.filter { !Self.summary.contains($0.label) })
            } else {
                ProgressView()
            }
        }
        .padding(.horizontal, 20)
        .padding(.top, 32)
        .padding(.bottom, 20)
        .task(id: copies) {
            try? await Task.sleep(for: .seconds(1.5))
            if !Task.isCancelled { copied = nil }
        }
    }

    private var subtitle: String {
        Self.summary.compactMap { label in fields?.first { $0.label == label }?.value }
            .map { $0.prefix(1).uppercased() + $0.dropFirst() }
            .joined(separator: " · ")
    }

    private func card(_ rows: [InfoField]) -> some View {
        VStack(spacing: 0) {
            ForEach(rows) { field in
                if field.id != rows.first?.id { Divider().padding(.leading, 16) }
                Button {
                    UIPasteboard.general.string = field.value
                    copied = field.id
                    copies += 1
                } label: {
                    HStack(spacing: 16) {
                        Text(field.label).foregroundStyle(.secondary).lineLimit(2).layoutPriority(1)
                        // A long label (a phone's name) wraps rather than squeezing the value away.
                        Text(field.value).lineLimit(1).truncationMode(.middle)
                            .frame(minWidth: 120, maxWidth: .infinity, alignment: .trailing)
                        Image(systemName: copied == field.id ? "checkmark" : "doc.on.doc").foregroundStyle(.secondary)
                            .frame(width: 24)
                    }
                    .padding(.horizontal, 16)
                    .padding(.vertical, 8)
                    .frame(minHeight: 52)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Copy \(field.label)")
                .accessibilityValue(field.value)
            }
        }
        .background(Color(uiColor: .secondarySystemBackground), in: RoundedRectangle(cornerRadius: 16))
    }
}
