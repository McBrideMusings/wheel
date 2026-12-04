//! A preference of the Mac app: one value for every window of the process, read from a file in the
//! app's support folder and written back on each change; kept in memory only without a file (the
//! hidden app).
use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Deref;
use std::path::PathBuf;
use std::rc::Rc;

pub trait Pref: Default + 'static {
    /// The file's name in `~/Library/Application Support/wheel-gpui`.
    const FILE: &'static str;
    /// What the value is, for the line a failed save prints.
    const WHAT: &'static str;
    /// The value `text` holds; None keeps the default.
    fn parse(text: &str) -> Option<Self>;
    fn text(&self) -> String;
}

/// Every store this process holds, one per preference type and file.
type Shared = RefCell<HashMap<(TypeId, Option<PathBuf>), Rc<dyn Any>>>;

pub struct Store<T> {
    value: T,
    file: Option<PathBuf>,
}

impl<T> Deref for Store<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T: Pref> Store<T> {
    pub fn load(file: Option<PathBuf>) -> Self {
        let value = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| T::parse(&t)).unwrap_or_default();
        Self { value, file }
    }

    pub fn default_file() -> PathBuf {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Library/Application Support/wheel-gpui").join(T::FILE)
    }

    /// The one store every window of this process reads and writes for `file`.
    pub fn shared(file: Option<PathBuf>) -> Rc<RefCell<Store<T>>> {
        thread_local! {
            static SHARED: Shared = RefCell::default();
        }
        let store = SHARED.with(|s| s.borrow_mut().entry((TypeId::of::<T>(), file.clone())).or_insert_with(|| Rc::new(RefCell::new(Store::<T>::load(file))) as Rc<dyn Any>).clone());
        store.downcast::<RefCell<Store<T>>>().expect("one type per key")
    }

    /// Changes the value with `change` and saves it.
    pub fn update(&mut self, change: impl FnOnce(&mut T)) {
        change(&mut self.value);
        let Some(file) = &self.file else { return };
        // Written beside the file and renamed over it, so a crash mid-save never leaves half a file.
        let saved = file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| {
            let staged = file.with_extension("saving");
            std::fs::write(&staged, self.value.text())?;
            std::fs::rename(&staged, file)
        });
        if let Err(error) = saved {
            eprintln!("wheel-gpui: the {} was not saved to {}: {error}", T::WHAT, file.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default, Debug, PartialEq)]
    struct Count(u32);
    impl Pref for Count {
        const FILE: &'static str = "count";
        const WHAT: &'static str = "count";
        fn parse(text: &str) -> Option<Self> {
            text.trim().parse().ok().map(Count)
        }
        fn text(&self) -> String {
            self.0.to_string()
        }
    }

    #[test]
    fn a_change_is_saved_and_read_back_and_windows_share_one_store() {
        let dir = std::env::temp_dir().join(format!("wheel-prefs-{}", std::process::id()));
        let file = dir.join("nested/count");
        let store = Store::<Count>::shared(Some(file.clone()));
        assert_eq!(**store.borrow(), Count(0));
        store.borrow_mut().update(|c| c.0 = 7);
        assert!(Rc::ptr_eq(&store, &Store::<Count>::shared(Some(file.clone()))));
        assert_eq!(*Store::<Count>::load(Some(file.clone())), Count(7));
        assert!(!file.with_extension("saving").exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
