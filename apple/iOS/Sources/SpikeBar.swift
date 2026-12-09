import SwiftUI
import WebKit
import WheelUI

@MainActor @Observable final class SpikeState {
    static let shared = SpikeState()
    var collapsed = ProcessInfo.processInfo.environment["WHEEL_SPIKE_COLLAPSED"] != nil
}

/// Throwaway: `WHEEL_SPIKE_BAR=1` header + toolbar + pill, `2` toolbar + pill, `3` toolbar alone.
struct SpikeBar: View {
    let model: PhoneModel
    let pane: String
    let browser: PhoneBrowser
    let variant: Int
    @State private var watch: NSKeyValueObservation?

    static let env = ProcessInfo.processInfo.environment
    static var variant: Int? { env["WHEEL_SPIKE_BAR"].flatMap(Int.init) }
    static var safeTop: CGFloat {
        UIApplication.shared.connectedScenes.compactMap { ($0 as? UIWindowScene)?.keyWindow }.first?.safeAreaInsets.top ?? 0
    }
    /// A page that cannot scroll gets a frame between the bars instead of running under them.
    private var fit: Bool { Self.env["WHEEL_SPIKE_FIT"] != nil }
    private var collapsed: Bool { SpikeState.shared.collapsed }
    private var lift: CGFloat { variant == 3 ? Racks.Pill.bottom : Racks.Pill.bottom + Racks.Pill.height + 10 }
    private var top: CGFloat { Self.safeTop + (variant == 1 && !collapsed ? 60 : 0) }
    private var bottom: CGFloat { collapsed ? 54 : lift + 48 + 8 }

    var body: some View {
        ZStack(alignment: .bottom) {
            if fit {
                Color(uiColor: browser.view.underPageBackgroundColor)
                BrowserContent(browser: browser).padding(.top, top).padding(.bottom, bottom)
                    .onAppear { Task { try? await Task.sleep(for: .seconds(7)); NSLog("spike viewport %f", browser.view.bounds.height) } }
            } else {
                BrowserContent(browser: browser).ignoresSafeArea()
            }
            toolbar
                .padding(.horizontal, 12)
                .padding(.bottom, lift)
                .offset(y: collapsed ? lift + 60 : 0)
                .opacity(collapsed ? 0 : 1)
            if collapsed {
                Text(host).font(.system(size: 13, weight: .medium)).foregroundStyle(Racks.Tone.textPrimary.color)
                    .padding(.horizontal, 14).frame(height: 30)
                    .modifier(Floating(shape: Capsule()))
                    .padding(.bottom, 18)
                    .transition(.opacity.combined(with: .scale(scale: 1.4)))
                    .onTapGesture { SpikeState.shared.collapsed = false }
            }
        }
        .ignoresSafeArea(.container)
        .environment(\.colorScheme, .dark)
        .animation(.snappy(duration: 0.28), value: collapsed)
        .task { await run() }
    }

    private var host: String { URL(string: browser.address)?.host() ?? browser.address }

    private func run() async {
        let scroll = browser.view.scrollView
        scroll.contentInsetAdjustmentBehavior = .never
        guard !fit else { return }
        let start = Self.safeTop + (variant == 1 ? 60 : 0)
        scroll.contentInset = UIEdgeInsets(top: start, left: 0, bottom: lift + 56, right: 0)
        scroll.setContentOffset(CGPoint(x: 0, y: -start), animated: false)
        try? await Task.sleep(for: .seconds(6))
        scroll.setContentOffset(CGPoint(x: 0, y: -start), animated: false)
        var last = -start
        var run: CGFloat = 0
        watch = scroll.observe(\.contentOffset, options: [.new]) { view, _ in
            MainActor.assumeIsolated {
                let y = view.contentOffset.y
                let step = y - last
                last = y
                run = (step > 0) == (run > 0) ? run + step : step
                if run > 30 { SpikeState.shared.collapsed = true }
                if run < -30 { SpikeState.shared.collapsed = false }
            }
        }
        guard Self.env["WHEEL_SPIKE_PLAY"] != nil else { return }
        try? await Task.sleep(for: .seconds(6))
        await glide(scroll, by: 700, over: 1.6)
        try? await Task.sleep(for: .seconds(1.5))
        await glide(scroll, by: -250, over: 0.8)
    }

    private func glide(_ scroll: UIScrollView, by distance: CGFloat, over seconds: Double) async {
        let from = scroll.contentOffset.y
        let frames = Int(seconds * 60)
        for i in 1...frames {
            let t = CGFloat(i) / CGFloat(frames)
            scroll.contentOffset.y = from + distance * t * t * (3 - 2 * t)
            try? await Task.sleep(for: .milliseconds(16))
        }
    }

    private var toolbar: some View {
        HStack(spacing: 8) {
            HStack(spacing: 0) { button("chevron.backward", .back); button("house", .home) }
                .padding(.horizontal, 4).frame(height: 48).modifier(Floating(shape: Capsule()))
            Text(host).font(.system(size: 15)).lineLimit(1).foregroundStyle(Racks.Tone.textPrimary.color)
                .frame(maxWidth: .infinity).frame(height: 48).modifier(Floating(shape: Capsule()))
            Image(systemName: "ellipsis").font(.system(size: 18, weight: .semibold))
                .foregroundStyle(Racks.Tone.textPrimary.color)
                .frame(width: 48, height: 48).modifier(Floating(shape: Circle()))
        }
    }

    private func button(_ symbol: String, _ which: BrowserButton) -> some View {
        Button { model.press(which, in: pane) } label: {
            Image(systemName: symbol).font(.system(size: 18, weight: .semibold)).frame(width: 40, height: 44)
        }
        .buttonStyle(.plain)
        .foregroundStyle(Racks.Tone.textPrimary.color.opacity(browser.enabled(which) ? 1 : 0.3))
    }
}

private struct Floating<S: InsettableShape>: ViewModifier {
    let shape: S
    func body(content: Content) -> some View {
        content
            .background(Racks.floatingControl, in: shape)
            .background(.ultraThinMaterial, in: shape)
            .overlay { shape.strokeBorder(Racks.Tone.surfaceRaised.color, lineWidth: 1) }
            .shadow(color: .black.opacity(0.35), radius: 12, y: 8)
    }
}
