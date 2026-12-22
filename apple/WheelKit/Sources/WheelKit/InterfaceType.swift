/// The app's own font, outside chats and terminals (`interface.font.*`, this machine's).
public struct InterfaceType: Equatable, Sendable {
    public static let defaultSize = 14

    public private(set) var size = InterfaceType.defaultSize
    public private(set) var family = "system"

    public init() {}

    public init(settings: [SettingInfo]) {
        let value = { (key: String) in settings.first { $0.key == key }?.value }
        size = value("interface.font.size").flatMap(Int.init) ?? size
        family = value("interface.font.family") ?? family
    }

    /// How many Dynamic Type steps the size moves the phone's own text setting, one a point.
    public var typeSteps: Int { size - InterfaceType.defaultSize }
}
