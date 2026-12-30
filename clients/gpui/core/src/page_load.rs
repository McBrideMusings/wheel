//! Whether what a page shows arrived whole. A page asks wheeld for its document, then for its scripts, styles and data;
//! WebKit finishes the load even when one of those was lost with the connection.

#[derive(Default)]
pub struct PageLoad {
    number: u64,
    finished: bool,
    lost: bool,
}

impl PageLoad {
    /// Another load of the page began.
    pub fn started(&mut self) {
        *self = PageLoad { number: self.number + 1, finished: false, lost: false };
    }

    /// The load ended with the page shown, or was stopped with the one before it still there.
    pub fn finished(&mut self) {
        self.finished = true;
    }

    /// The page's process is gone and nothing loads it again.
    pub fn blank(&mut self) {
        self.finished = false;
    }

    /// The load a request made now belongs to; none once it finished, when the page asks for more by its own choice.
    pub fn loading(&self) -> Option<u64> {
        (!self.finished).then_some(self.number)
    }

    /// A request of load `number` never reached wheeld.
    pub fn lost(&mut self, number: u64) {
        self.lost |= self.number == number;
    }

    pub fn whole(&self) -> bool {
        self.finished && !self.lost
    }
}

#[cfg(test)]
mod tests {
    use super::PageLoad;

    #[test]
    fn a_page_is_whole_once_its_load_finished_with_nothing_lost() {
        let mut load = PageLoad::default();
        assert!(!load.whole(), "nothing loaded yet");
        load.started();
        let first = load.loading().unwrap();
        assert!(!load.whole(), "cut off before it finished");
        load.finished();
        assert!(load.whole());
        assert_eq!(load.loading(), None, "a page that polls loses nothing of its load");
        load.lost(first);
        assert!(!load.whole(), "data asked for while loading was lost after the document finished");

        load.started();
        load.lost(first);
        load.finished();
        assert!(load.whole(), "a late loss of the load before is not this one's");
        load.blank();
        assert!(!load.whole());
    }
}
