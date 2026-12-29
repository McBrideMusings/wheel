import SwiftUI
import WheelKit
import WheelUI

/// The gear: this iPhone's own settings (the message field's speech buttons, speech and voice) and
/// the machines it is paired with, in the order home lists them. Each machine row opens the same
/// `MachinePage` its ⋯ on home opens; nothing here edits a machine's files.
struct SettingsView: View {
    let servers: ServerList
    /// Shown as a pane's page rather than the gear's sheet, so there is nothing to dismiss.
    var inPane = false
    @Environment(\.dismiss) private var dismiss
    @AppStorage(ComposerButtons.dictation) private var showsDictation = true
    @AppStorage(ComposerButtons.voice) private var showsVoice = true
    @State private var path: [SettingsRoute]
    @State private var adding = false

    /// `opening`: a page to show on opening, as a tap on its row does (a check's launch variable).
    init(servers: ServerList, opening: SettingsRoute? = nil, inPane: Bool = false) {
        self.servers = servers
        self.inPane = inPane
        _path = State(initialValue: opening.map { [$0] } ?? [])
    }

    var body: some View {
        NavigationStack(path: $path) {
            Form {
                Section {
                    Toggle("Dictation button", isOn: $showsDictation)
                        .accessibilityIdentifier("composer-dictation")
                    Toggle("Voice mode button", isOn: $showsVoice)
                        .accessibilityIdentifier("composer-voice")
                } header: {
                    Text("Message field")
                } footer: {
                    Text("Which speech buttons an agent's message field shows on this iPhone.")
                }
                Section {
                    NavigationLink("Speech and voice", value: SettingsRoute.speech)
                        .accessibilityIdentifier("settings speech")
                }
                Section {
                    ForEach(servers.servers) { server in
                        NavigationLink(value: SettingsRoute.machine(server)) { ServerMark(model: server) }
                            .accessibilityIdentifier("machine \(server.serverName)")
                    }
                    .onMove { servers.move(fromOffsets: $0, toOffset: $1) }
                    Button("Add Machine…") { adding = true }
                        .accessibilityIdentifier("settings add machine")
                } header: {
                    HStack {
                        Text("Machines on this iPhone")
                        Spacer()
                        if servers.several { EditButton().font(.footnote) }
                    }
                } footer: {
                    Text("Home lists machines in this order.")
                }
            }
            .navigationTitle("Settings")
            .navigationBarTitleDisplayMode(.inline)
            .navigationDestination(for: SettingsRoute.self) { route in
                switch route {
                case .speech:
                    SpeechList(servers: servers).navigationTitle("Speech and voice")
                case .machine(let id):
                    if let server = servers.servers.first(where: { ObjectIdentifier($0) == id }) {
                        MachinePage(model: server, servers: servers)
                    }
                }
            }
            .toolbar { if !inPane { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } } }
        }
        .sheet(isPresented: $adding, onDismiss: { servers.cancelAdding() }) {
            AddHostView(model: servers.adding, servers: servers, adding: true)
        }
        .onChange(of: ObjectIdentifier(servers.adding)) { _, _ in adding = false }
        .accessibilityIdentifier("settings")
    }
}

/// A page the gear's stack pushes: Speech and voice, or one machine's page by its model's identity.
enum SettingsRoute: Hashable {
    case speech
    case machine(ObjectIdentifier)
    static func machine(_ model: PhoneModel) -> SettingsRoute { .machine(ObjectIdentifier(model)) }
}

/// One opening of the gear: a new value each time, so the sheet starts fresh on its opening page.
struct SettingsOpening: Identifiable {
    let id = UUID()
    let route: SettingsRoute?
}

/// One machine: its name, its settings and its projects' settings, all kept on that machine, and
/// Forget. The gear's machine rows and the machine's ⋯ › Settings on home both open this view.
struct MachinePage: View {
    let model: PhoneModel
    let servers: ServerList
    @Environment(\.dismiss) private var dismiss
    @State private var forgetting = false
    /// A section a check opens: `WHEEL_SECTION=<name>`.
    @State private var checked: String?

    var body: some View {
        Form {
            Section {
                LabeledContent("Status", value: model.isConnected ? "Connected" : "Not connected")
                NavigationLink { RenameView(model: model) } label: {
                    LabeledContent("Name", value: model.serverName)
                }
                .disabled(!model.isConnected)
                .accessibilityIdentifier("machine name")
            } footer: {
                Text("The name and settings are kept on \(model.serverName); every Mac and iPhone paired with it shows them.")
            }
            Section("This machine") {
                if model.settingsLoaded {
                    NavigationLink("Appearance") { AppearanceView(model: model, layer: .global) }
                    ForEach(SettingSection.grouping(model.settings), id: \.name) { section in
                        NavigationLink(section.name) { MachineSettings(model: model, section: section.name) }
                    }
                } else {
                    Text(model.isConnected ? "Asking \(model.serverName) for its settings…" : "Not connected to \(model.serverName)")
                        .foregroundStyle(.secondary)
                }
            }
            if !model.spaces.isEmpty {
                Section("Projects") {
                    ForEach(model.spaces) { space in
                        NavigationLink(space.name) { ProjectSettings(model: model, space: space) }
                    }
                }
            }
            Section {
                Button("Forget This Machine", role: .destructive) { forgetting = true }
            }
        }
        .navigationTitle(model.serverName)
        .navigationBarTitleDisplayMode(.inline)
        .navigationDestination(item: $checked) { MachineSettings(model: model, section: $0) }
        .onAppear {
            Log.info("machine page \(model.serverName) shown")
            model.askSettings(for: nil)
        }
        #if DEBUG
        .task(id: model.settingsLoaded) {
            if model.settingsLoaded { checked = ProcessInfo.processInfo.environment["WHEEL_SECTION"] }
        }
        #endif
        .confirmationDialog("Forget \(model.serverName)?", isPresented: $forgetting, titleVisibility: .visible) {
            Button("Forget", role: .destructive) {
                servers.remove(model)
                dismiss()
            }
        } message: {
            Text("Its sessions leave home. Pair it again to bring it back.")
        }
        .accessibilityIdentifier("machine page")
    }
}

/// One section of a machine's settings, each row editing that machine's `wheel.toml`.
private struct MachineSettings: View {
    let model: PhoneModel
    let section: String

    var body: some View {
        Form {
            ForEach(SettingSection.grouping(model.settings).filter { $0.name == section }, id: \.name) { section in
                Section {
                    ForEach(section.settings) { setting in
                        SettingRow(model: model, setting: setting, field: SettingField(layer: .global, key: setting.key))
                    }
                }
            }
        }
        .navigationTitle(section)
    }
}

/// One project's `wheel.toml` on its machine.
private struct ProjectSettings: View {
    let model: PhoneModel
    let space: SpaceInfo

    var body: some View {
        SettingsList(model: model, layer: .project)
            .navigationTitle(space.name)
            .onAppear { model.askSettings(for: space.id) }
    }
}

/// The machine's name, written to its `server.name`, so every client paired with it shows it.
private struct RenameView: View {
    let model: PhoneModel
    @Environment(\.dismiss) private var dismiss
    @State private var draft = ""
    private static let field = SettingField(layer: .global, key: "server.name")
    /// wheeld counts `chars()`, Unicode scalars, not the grapheme clusters `String.count` counts.
    private var length: Int { draft.unicodeScalars.count }

    var body: some View {
        Form {
            Section {
                TextField("Hostname", text: $draft)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .submitLabel(.done)
                    .onSubmit(save)
                    .accessibilityIdentifier("rename field")
            } footer: {
                VStack(alignment: .leading, spacing: 4) {
                    Text("\(length)/80 · Leave it empty to use the machine's hostname.")
                    if let refusal = model.settingRefusals[Self.field] {
                        Label(refusal, systemImage: "xmark").foregroundStyle(.red)
                    }
                }
            }
        }
        .navigationTitle("Name")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .confirmationAction) {
                Button("Save", action: save).disabled(draft == model.serverName || length > 80 || !model.isConnected)
            }
        }
        .onAppear { draft = model.host?.name ?? "" }
    }

    private func save() {
        guard draft != model.serverName, length <= 80 else { return }
        model.setSetting(Self.field, to: draft)
        dismiss()
    }
}

/// This iPhone's choice of which speech buttons the composer shows, kept in its user defaults.
enum ComposerButtons {
    static let dictation = "composer.dictation"
    static let voice = "composer.voice"
}

/// Every key the daemon reports, a section per key prefix, each row editing this layer's file.
private struct SettingsList: View {
    let model: PhoneModel
    let layer: SettingField.Layer

    var body: some View {
        if !model.settingsLoaded {
            ContentUnavailableView(model.isConnected ? "Asking the Mac for its settings…" : "Not connected to the Mac",
                                   systemImage: "gearshape")
        } else {
            Form {
                Section {
                    NavigationLink("Appearance") { AppearanceView(model: model, layer: layer) }
                        .accessibilityIdentifier("appearance-\(layer.rawValue)")
                }
                ForEach(SettingSection.grouping(model.settings.filter { layer == .global || $0.step == nil || !$0.machineOnly }), id: \.name) { section in
                    Section(section.name) {
                        ForEach(section.settings) { setting in
                            SettingRow(model: model, setting: setting, field: SettingField(layer: layer, key: setting.key))
                        }
                    }
                }
            }
        }
    }
}

/// One key in one layer: a field showing what that file sets, the layer below's value as its
/// placeholder while the file sets nothing, and the key's help. Return saves; blank removes the key.
private struct SettingRow: View {
    let model: PhoneModel
    let setting: SettingInfo
    let field: SettingField
    @State private var text = ""
    @State private var number = 0.0
    @FocusState private var focused: Bool

    private var stored: String? { field.layer == .global ? setting.machine : setting.project }
    private var inherited: String { field.layer == .global ? setting.default : setting.global }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            if let step = setting.step, let min = setting.min, let max = setting.max {
                LabeledContent(SettingSection.rowLabel(setting.key), value: "\(Int(number)) \(setting.unit ?? "")")
                Slider(value: $number, in: min...max, step: step) {
                    Text(SettingSection.rowLabel(setting.key))
                } onEditingChanged: { dragging in
                    if !dragging { model.setSetting(field, to: String(Int(number))) }
                }
                .accessibilityIdentifier("setting-\(field.layer.rawValue)-\(setting.key)")
            } else {
            HStack {
                Text(SettingSection.rowLabel(setting.key))
                TextField(inherited, text: $text)
                    .multilineTextAlignment(.trailing)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .focused($focused)
                    .onSubmit { model.setSetting(field, to: text) }
                    .accessibilityIdentifier("setting-\(field.layer.rawValue)-\(setting.key)")
            }
            }
            if let refusal = model.settingRefusals[field] {
                Label(refusal, systemImage: "xmark").font(.caption).foregroundStyle(.red)
            }
            if let problem = setting.problem {
                Label(problem, systemImage: "exclamationmark.triangle").font(.caption).foregroundStyle(.orange)
            }
            Text(help).font(.caption).foregroundStyle(.secondary)
            Text(setting.key).font(.system(.caption2, design: .monospaced)).foregroundStyle(.secondary)
        }
        .onAppear {
            text = stored ?? ""
            number = Double(stored ?? inherited) ?? 0
        }
        // Another client's change shows here unless this field is being typed in.
        .onChange(of: stored) { _, new in
            if !focused { text = new ?? "" }
            number = Double(new ?? inherited) ?? 0
        }
    }

    private var help: String {
        switch field.layer {
        case .global: stored == nil ? "\(setting.help) Not set: wheel's default." : "\(setting.help) Default: \(setting.default)."
        case .project: stored == nil ? "\(setting.help) Not set here: the global value." : "\(setting.help) Global: \(setting.global)."
        }
    }
}

/// Settings › Speech and voice: the Parakeet dictation and voice mode use on this phone, and every model with
/// its size, source, folder and whether it is here, each with Download or Redownload and Remove.
/// It runs on the phone alone, so it works with the Mac out of reach.
private struct SpeechList: View {
    let servers: ServerList
    @State private var models = SpeechModels.shared

    var body: some View {
        content.onAppear {
            Log.info("speech and voice shown")
            models.listVoices()
        }
    }

    private var content: some View {
        Form {
            Section {
                HStack(spacing: 12) {
                    Picker("Voice",selection: Binding(get: { models.pickedVoice ?? "" }, set: { models.chooseVoice($0) })) {
                        ForEach(models.voices) { Text("\($0.name) (\($0.detail(models.language)))").tag($0.id) }
                    }
                    .pickerStyle(.menu)
                    .accessibilityIdentifier("speech-voice")
                    Button { models.hearVoice() } label: {
                        Image(systemName: "speaker.wave.2").frame(width: 44, height: 44).contentShape(Rectangle())
                    }
                        .buttonStyle(.borderless)
                        .disabled(Voice.shared.phase != .off)
                        .accessibilityLabel("Hear the voice")
                        .accessibilityIdentifier("speech-hear-voice")
                }
                // The 44 pt target takes the row's insets, so the row is as tall as a plain one and the icon stays by the edge.
                .listRowInsets(EdgeInsets(top: 4, leading: 16, bottom: 4, trailing: 6))
            } header: {
                Text("Voice")
            } footer: {
                Text("Better voices: Settings › Accessibility › Spoken Content.")
            }
            ForEach(servers.servers) { server in
                NarratorSection(model: server, named: servers.several)
            }
            Section {
                Picker("Model", selection: Binding(get: { models.chosen.id },
                                                            set: { id in models.choose(SpeechModels.speechToText.first { $0.id == id } ?? SpeechModels.v3) })) {
                    ForEach(SpeechModels.speechToText) { Text($0.name).tag($0.id) }
                }
                .disabled(models.inUse(models.chosen) != nil || models.busy)
                .accessibilityIdentifier("speech-choice")
            } header: {
                Text("Speech to text")
            } footer: {
                Text(models.inUse(models.chosen).map { "The model cannot change now: \($0)" }
                     ?? "v3 is multilingual. v2 hears English only, returns text sooner (58 ms against 92 ms after you stop) and gets fewer developer terms right (87% against 92%) in Wheel’s benchmark.")
            }
            Section("Models") {
                ForEach(SpeechModels.all) { SpeechRow(models: models, model: $0) }
            }
            if let problem = models.problem {
                Section { Label(problem, systemImage: "exclamationmark.triangle").foregroundStyle(.orange) }
            }
        }
        .confirmationDialog("Download \(models.offered?.name ?? "")?", isPresented: Binding(get: { models.offered != nil && models.downloading == nil },
                                                                                            set: { if !$0 && models.downloading == nil { models.cancel() } }),
                            titleVisibility: .visible) {
            Button("Download") { if let offered = models.offered { models.download(offered) } }
            Button("Cancel", role: .cancel) { models.cancel() }
        } message: {
            if let offered = models.offered {
                Text("\(offered.name) is not on this iPhone. Wheel downloads it (\(offered.size)) once from \(offered.source) into \(SpeechModels.folder(of: offered).path), then uses it.")
            }
        }
    }
}

/// The model that speaks for each agent in voice mode, kept by one machine.
private struct NarratorSection: View {
    let model: PhoneModel
    let named: Bool

    private var settings: [(title: String, setting: SettingInfo)] {
        [("Claude", "agent.claude.voice_model"), ("Codex", "agent.codex.voice_model")].compactMap { title, key in
            model.settings.first { $0.key == key }.map { (title, $0) }
        }
    }

    var body: some View {
        Section {
            ForEach(settings, id: \.setting.key) { title, setting in
                Picker(title, selection: Binding(
                    get: { setting.value },
                    set: { model.setSetting(SettingField(layer: .global, key: setting.key), to: $0 == setting.default ? "" : $0) })) {
                    ForEach(setting.choices, id: \.self) { Text(Self.name($0, in: setting)).tag($0) }
                }
                .pickerStyle(.menu)
                .disabled(!model.isConnected)
                .accessibilityIdentifier("narrator-\(setting.key)")
                if let refusal = model.settingRefusals[SettingField(layer: .global, key: setting.key)] {
                    Label(refusal, systemImage: "xmark").font(.caption).foregroundStyle(.red)
                }
                if let problem = setting.problem {
                    Label(problem, systemImage: "exclamationmark.triangle").font(.caption).foregroundStyle(.orange)
                }
            }
        } header: {
            Text(named ? "Narrator model — \(model.serverName)" : "Narrator model")
        } footer: {
            Text(!model.isConnected ? "Not connected to \(model.serverName)."
                 : settings.isEmpty ? "\(model.serverName) needs a newer wheeld to choose this."
                 : "Speaks for the agent in voice mode. Uses that account’s usage.")
        }
        .onAppear { model.askSettings(for: nil) }
    }

    /// The daemon's name for a model (a bare word capitalised), with "(default)" after the default.
    static func name(_ value: String, in setting: SettingInfo) -> String {
        var name = setting.choices.firstIndex(of: value).flatMap { setting.choiceNames.indices.contains($0) ? setting.choiceNames[$0] : nil } ?? value
        if !name.contains(where: \.isNumber) { name = name.prefix(1).uppercased() + name.dropFirst() }
        return value == setting.default ? "\(name) (default)" : name
    }
}

private struct SpeechRow: View {
    let models: SpeechModels
    let model: SpeechModel

    var body: some View {
        let here = models.onDisk(model)
        let loading = models.downloading == model
        let held = models.inUse(model)
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .firstTextBaseline) {
                Text(model.name).font(.headline)
                Spacer()
                Text(model.size).font(.subheadline.monospacedDigit()).foregroundStyle(.secondary)
            }
            Text(model.role + (model == models.chosen ? ", in use" : "")).font(.caption).foregroundStyle(.secondary)
            Text("From \(model.source)").font(.caption).foregroundStyle(.secondary)
            Text(SpeechModels.folder(of: model).path).font(.caption2.monospaced()).foregroundStyle(.secondary).lineLimit(2).truncationMode(.middle)
            if loading {
                ProgressView(value: models.progress) { Text("Downloading, \(Int(models.progress * 100))%").font(.caption) }
            } else {
                Text(here ? "On this iPhone" : "Not downloaded").font(.caption).foregroundStyle(here ? .green : .secondary)
            }
            HStack {
                if loading {
                    Button("Cancel") { models.cancel() }
                } else {
                    Button(here ? "Redownload" : "Download") { models.download(model) }
                        .disabled(models.busy || held != nil)
                    if here {
                        Button("Remove", role: .destructive) { models.remove(model) }
                            .disabled(held != nil)
                    }
                }
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            if let held { Text(held).font(.caption).foregroundStyle(.secondary) }
        }
        .accessibilityIdentifier("speech-model-\(model.id)")
    }
}
