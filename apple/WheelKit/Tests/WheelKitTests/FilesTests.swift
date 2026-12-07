import Foundation
import Testing
@testable import WheelKit

@Test func aFileAddressEncodesWhatAQueryWouldSplitOn() {
    let daemon = URL(string: "wss://mac.local:7420/ws?token=x")!
    let address = Files.address(daemon: daemon, path: "a b&c+d.png", cwd: "/x")
    #expect(address.absoluteString == "https://mac.local:7420/file?path=a%20b%26c%2Bd.png&cwd=%2Fx")
}
