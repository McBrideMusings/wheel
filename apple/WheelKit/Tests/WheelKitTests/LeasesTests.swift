import Testing
@testable import WheelKit

@Suite struct LeasesTests {
    @Test func requestsPastTheLimitWaitAndTakeTheConnectionsThatComeBackInOrder() {
        var leases = Leases<String>(limit: 2)
        guard case .open = leases.ask(1, fresh: false), case .open = leases.ask(2, fresh: false) else {
            Issue.record("the first two requests open connections")
            return
        }
        guard case .wait = leases.ask(3, fresh: false), case .wait = leases.ask(4, fresh: false) else {
            Issue.record("requests past the limit wait")
            return
        }
        #expect(leases.held == 2)
        guard case .reuse(3, "a") = leases.giveBack("a") else {
            Issue.record("the first waiter takes the connection that came back")
            return
        }
        guard case .open(4) = leases.closed() else {
            Issue.record("a closed connection's place goes to the next waiter")
            return
        }
        #expect(leases.held == 2)
        guard case .none = leases.giveBack("a"), case .none = leases.giveBack("b") else {
            Issue.record("with nobody waiting a connection goes idle")
            return
        }
        #expect(leases.idle == ["a", "b"])
        #expect(leases.held == 2)
    }

    @Test func anIdleConnectionIsReusedBeforeANewOneOpens() {
        var leases = Leases<String>(limit: 4)
        _ = leases.ask(1, fresh: false)
        _ = leases.giveBack("a")
        guard case .reuse("a") = leases.ask(2, fresh: false) else {
            Issue.record("the idle connection carries the next request")
            return
        }
        #expect(leases.held == 1)
    }

    @Test func aFreshRequestNeverTakesAnIdleConnection() {
        var leases = Leases<String>(limit: 1)
        _ = leases.ask(1, fresh: false)
        _ = leases.giveBack("a")
        guard case .replace("a") = leases.ask(2, fresh: true) else {
            Issue.record("at the limit a fresh request replaces the idle connection")
            return
        }
        #expect(leases.held == 1)
        #expect(leases.idle.isEmpty)
        guard case .wait = leases.ask(3, fresh: true), case .replace(3, "b") = leases.giveBack("b") else {
            Issue.record("a fresh waiter gets a new connection in place of one that came back")
            return
        }
    }

    @Test func aForgottenWaiterIsSkippedAndADroppedIdleConnectionFreesItsPlace() {
        var leases = Leases<String>(limit: 1)
        _ = leases.ask(1, fresh: false)
        _ = leases.ask(2, fresh: false)
        leases.forget(2)
        guard case .none = leases.giveBack("a") else {
            Issue.record("nobody waits once the waiter is forgotten")
            return
        }
        #expect(leases.dropIdle { $0 == "a" })
        #expect(!leases.dropIdle { $0 == "a" })
        #expect(leases.held == 0)
        guard case .open = leases.ask(3, fresh: false) else {
            Issue.record("the dropped connection's place is free")
            return
        }
    }
}
