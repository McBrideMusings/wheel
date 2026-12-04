//! The Go runtime linked with libtailscale runs from wheeld's start, whether or not the tailnet is
//! on. A signal delivered on one of its threads lands on a goroutine's small stack unless the
//! handler asks for the alternate one, and Go ends the process when a handler does not.

/// The handler installed for `signal` when it runs on the interrupted stack.
fn without_onstack(signal: i32) -> Option<libc::sigaction> {
    // SAFETY: reads a signal's action into a zeroed struct. Signals that cannot be caught fail the
    // read or have no handler.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        let handled = libc::sigaction(signal, std::ptr::null(), &mut action) == 0
            && action.sa_sigaction != libc::SIG_DFL
            && action.sa_sigaction != libc::SIG_IGN;
        (handled && action.sa_flags & libc::SA_ONSTACK == 0).then_some(action)
    }
}

/// Add `SA_ONSTACK` to every signal handler installed so far. Called once, after wheeld's own
/// handlers are registered; a handler installed with `sigaction` after it sets the flag itself.
pub fn on_alternate_stack() {
    for signal in 1..32 {
        if let Some(mut action) = without_onstack(signal) {
            action.sa_flags |= libc::SA_ONSTACK;
            // SAFETY: writes back the action just read, with one flag added.
            unsafe { libc::sigaction(signal, &action, std::ptr::null_mut()) };
        }
    }
}

/// The signals whose handler would run on the interrupted stack.
pub fn without_alternate_stack() -> Vec<i32> {
    (1..32).filter(|&signal| without_onstack(signal).is_some()).collect()
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn every_handler_runs_on_the_alternate_stack() {
        use tokio::signal::unix::{signal, SignalKind};
        let _kept: Vec<_> = [SignalKind::child(), SignalKind::user_defined2()].into_iter().map(|k| signal(k).unwrap()).collect();
        super::on_alternate_stack();
        assert_eq!(super::without_alternate_stack(), Vec::<i32>::new());
    }
}
