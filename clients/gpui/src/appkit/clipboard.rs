//! The general pasteboard: the pairing code as a concealed item that is cleared after its minute
//! unless something else was copied, the plain text the check reads and writes, and the private
//! pasteboard the check uses in its place.
use objc2::{
    rc::Retained,
    runtime::{AnyClass, Imp, NSObjectProtocol, ProtocolObject, Sel},
    msg_send, sel, ClassType,
};
use objc2_app_kit::{NSPasteboard, NSPasteboardNameGeneral, NSPasteboardTypeString};
use objc2_foundation::{NSActivityOptions, NSArray, NSData, NSProcessInfo, NSString};
use std::cell::RefCell;
use std::sync::OnceLock;

/// The concealed-pasteboard marker clipboard managers honour: an item that carries it is not recorded.
const CONCEALED: &str = "org.nspasteboard.ConcealedType";

/// The concealed text waiting to be cleared, and the activity that keeps the system from napping
/// the app past the clear.
struct Pending {
    text: String,
    activity: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

thread_local! {
    static PENDING: RefCell<Option<Pending>> = const { RefCell::new(None) };
}

fn string_type() -> &'static NSString {
    // SAFETY: an AppKit constant.
    unsafe { NSPasteboardTypeString }
}

/// Write `text` as a concealed item; `clear_concealed` removes it later. A new write replaces the
/// one waiting to be cleared.
pub fn write_concealed(text: &str) {
    let board = NSPasteboard::generalPasteboard();
    let concealed = NSString::from_str(CONCEALED);
    board.clearContents();
    // SAFETY: two pasteboard types and no owner.
    unsafe { board.declareTypes_owner(&NSArray::from_slice(&[string_type(), &*concealed]), None) };
    board.setString_forType(&NSString::from_str(text), string_type());
    board.setData_forType(Some(&NSData::new()), &concealed);
    let info = NSProcessInfo::processInfo();
    let activity = info.beginActivityWithOptions_reason(NSActivityOptions::UserInitiatedAllowingIdleSystemSleep, &NSString::from_str("clearing the pairing code from the clipboard"));
    if let Some(old) = PENDING.with(|p| p.borrow_mut().replace(Pending { text: text.to_owned(), activity })) {
        // SAFETY: the token beginActivity handed back, ended once.
        unsafe { info.endActivity(&old.activity) };
    }
}

/// Clear the concealed item written last, if the pasteboard still holds it: Some(true) when it was
/// cleared, Some(false) when something else was copied since and was left alone, None when no item waits.
/// The pasteboard's change count is no test: a clipboard manager or the system touches it after a write.
pub fn clear_concealed() -> Option<bool> {
    let pending = PENDING.with(|p| p.borrow_mut().take())?;
    // SAFETY: the token beginActivity handed back, ended once.
    unsafe { NSProcessInfo::processInfo().endActivity(&pending.activity) };
    let held = text().is_some_and(|t| t == pending.text);
    if held {
        NSPasteboard::generalPasteboard().clearContents();
    }
    Some(held)
}

/// Whether the general pasteboard carries the concealed marker.
pub fn concealed() -> bool {
    NSPasteboard::generalPasteboard().types().is_some_and(|t| t.iter().any(|t| t.to_string() == CONCEALED))
}

/// The general pasteboard's text.
pub fn text() -> Option<String> {
    NSPasteboard::generalPasteboard().stringForType(string_type()).map(|s| s.to_string())
}

/// Replace the general pasteboard's contents with `text`.
pub fn set_text(text: &str) {
    let board = NSPasteboard::generalPasteboard();
    board.clearContents();
    board.setString_forType(&NSString::from_str(text), string_type());
}

/// The name of the pasteboard this process copies to: the private one once `use_private` ran.
pub fn name() -> String {
    NSPasteboard::generalPasteboard().name().to_string()
}

/// The private pasteboard and `+pasteboardWithName:`'s own implementation, once `use_private` ran.
struct Private {
    board: usize,
    with_name: Imp,
}

static PRIVATE: OnceLock<Private> = OnceLock::new();

type GeneralPasteboard = unsafe extern "C-unwind" fn(&AnyClass, Sel) -> *mut NSPasteboard;
type PasteboardWithName = unsafe extern "C-unwind" fn(&AnyClass, Sel, *const NSString) -> *mut NSPasteboard;

/// Give this process a pasteboard of its own in place of the general one, for every copy and paste
/// in it: AppKit's, GPUI's and WebKit's, whose web content process copies through this one's
/// `+pasteboardWithName:`. The hidden check (`bin/check.rs`) then never reads what another process
/// copied and never overwrites the person's clipboard. Returns the private pasteboard's name; it is
/// released at exit.
pub fn use_private() -> String {
    let name = format!("com.piercemakes.wheel.hidden.{}", std::process::id());
    let class = NSPasteboard::class();
    let (Some(general), Some(with_name)) = (class.class_method(sel!(generalPasteboard)), class.class_method(sel!(pasteboardWithName:))) else {
        panic!("NSPasteboard answers neither +generalPasteboard nor +pasteboardWithName:");
    };
    let board = NSPasteboard::pasteboardWithName(&NSString::from_str(&name));
    // Set before the swap, so every call the swap sends here finds it.
    if PRIVATE.set(Private { board: Retained::into_raw(board) as usize, with_name: with_name.implementation() }).is_err() {
        return name;
    }
    let ours_general: GeneralPasteboard = private_general;
    let ours_with_name: PasteboardWithName = private_with_name;
    // SAFETY: each replacement has its selector's signature (`+ (NSPasteboard *)generalPasteboard`,
    // `+ (NSPasteboard *)pasteboardWithName:(NSPasteboardName)name`).
    unsafe {
        general.set_implementation(std::mem::transmute::<GeneralPasteboard, Imp>(ours_general));
        with_name.set_implementation(std::mem::transmute::<PasteboardWithName, Imp>(ours_with_name));
        libc::atexit(release_private);
    }
    name
}

fn private() -> &'static Private {
    PRIVATE.get().expect("set before the swap that calls this")
}

unsafe extern "C-unwind" fn private_general(_: &AnyClass, _: Sel) -> *mut NSPasteboard {
    private().board as *mut NSPasteboard
}

unsafe extern "C-unwind" fn private_with_name(class: &AnyClass, sel: Sel, name: *const NSString) -> *mut NSPasteboard {
    // SAFETY: AppKit's NSPasteboardNameGeneral constant, and a name the caller passed live or nil.
    if unsafe { name.as_ref().is_some_and(|n| n.isEqualToString(NSPasteboardNameGeneral)) } {
        return private().board as *mut NSPasteboard;
    }
    // SAFETY: the implementation this replaced, called with the arguments it was sent.
    unsafe { std::mem::transmute::<Imp, PasteboardWithName>(private().with_name)(class, sel, name) }
}

extern "C" fn release_private() {
    let board = private().board as *const NSPasteboard;
    // SAFETY: the pasteboard `use_private` kept for the process's life, released once at its exit;
    // `- (void)releaseGlobally` takes no arguments (objc2-app-kit leaves it out).
    unsafe { msg_send![board, releaseGlobally] }
}

/// Replace the general pasteboard's contents with the file at `path`, as Finder's Copy does.
pub fn set_file(path: &std::path::Path) -> bool {
    let url = objc2_foundation::NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    let board = NSPasteboard::generalPasteboard();
    board.clearContents();
    board.writeObjects(&NSArray::from_retained_slice(&[ProtocolObject::from_retained(url)]))
}
