//! The Files pane's Quick Look (ADR-0068): a `QLPreviewView` on a file on this Mac, for a file
//! with no viewer of its own, and the file type that decides whether Quick Look shows it.
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{MainThreadMarker, msg_send};
use objc2_app_kit::NSView;
use objc2_foundation::{NSRect, NSString, NSURL};

#[link(name = "QuickLookUI", kind = "framework")]
unsafe extern "C" {}
#[link(name = "UniformTypeIdentifiers", kind = "framework")]
unsafe extern "C" {}

/// What a file's extension says of it: the type's name, and whether Quick Look draws it. Quick
/// Look draws content (documents, pictures, video, audio, 3D), archives and fonts; a type the
/// system does not know, or bare data such as an executable, gets the info card.
#[derive(Clone, Debug, PartialEq)]
pub struct FileType {
    pub name: String,
    pub previews: bool,
    /// Video or audio, which plays from a stream.
    pub streams: bool,
}

/// The file type for extension `extension` (no dot), or None when the system does not know it.
pub fn file_type(extension: &str) -> Option<FileType> {
    if extension.is_empty() {
        return None;
    }
    let class = AnyClass::get(c"UTType")?;
    // SAFETY: UTType's class methods take an NSString and return an autoreleased UTType or nil.
    let of = |id: &str| -> Option<Retained<AnyObject>> { unsafe { msg_send![class, typeWithIdentifier: &*NSString::from_str(id)] } };
    let ty: Option<Retained<AnyObject>> = unsafe { msg_send![class, typeWithFilenameExtension: &*NSString::from_str(extension)] };
    let ty = ty?;
    let dynamic: bool = unsafe { msg_send![&*ty, isDynamic] };
    if dynamic {
        return None;
    }
    let conforms = |id: &str| of(id).is_some_and(|other| unsafe { msg_send![&*ty, conformsToType: &*other] });
    let previews = ["public.content", "public.archive", "public.font"].into_iter().any(conforms);
    let name: Option<Retained<NSString>> = unsafe { msg_send![&*ty, localizedDescription] };
    let name = name.map(|n| n.to_string()).unwrap_or_else(|| extension.to_uppercase());
    let streams = conforms("public.audiovisual-content");
    Some(FileType { name, previews, streams })
}

/// `ms` since the Unix epoch as Finder writes a date: medium date, short time, in this Mac's locale.
pub fn date(ms: u64) -> String {
    let (Some(dates), Some(formatter)) = (AnyClass::get(c"NSDate"), AnyClass::get(c"NSDateFormatter")) else { return String::new() };
    // SAFETY: NSDate's and NSDateFormatter's class methods; styles 2 (medium) and 1 (short).
    unsafe {
        let date: Retained<AnyObject> = msg_send![dates, dateWithTimeIntervalSince1970: ms as f64 / 1000.];
        let text: Retained<NSString> = msg_send![formatter, localizedStringFromDate: &*date, dateStyle: 2usize, timeStyle: 1usize];
        text.to_string()
    }
}

/// A Quick Look view of the file at `path`, sized `frame`.
pub fn view(path: &str, frame: NSRect, mtm: MainThreadMarker) -> Option<Retained<NSView>> {
    let class = AnyClass::get(c"QLPreviewView")?;
    // SAFETY: QLPreviewView's designated initializer; style 0 is QLPreviewViewStyleNormal.
    let _ = mtm;
    let view: Option<Retained<NSView>> = unsafe {
        let made: objc2::rc::Allocated<NSView> = msg_send![class, alloc];
        msg_send![made, initWithFrame: frame, style: 0usize]
    };
    let view = view?;
    show(&view, path);
    Some(view)
}

/// Point `view` at the file at `path`: an NSURL is a QLPreviewItem.
pub fn show(view: &NSView, path: &str) {
    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
    // SAFETY: `previewItem` takes any object conforming to QLPreviewItem, which NSURL does.
    unsafe {
        let _: () = msg_send![view, setPreviewItem: &*url];
        let _: () = msg_send![view, refreshPreviewItem];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_preview_and_unknown_or_bare_data_get_the_card() {
        for ext in ["pdf", "docx", "mp4", "mp3", "zip", "ttf", "usdz"] {
            assert!(file_type(ext).is_some_and(|t| t.previews), "{ext}: {:?}", file_type(ext));
        }
        assert_eq!(file_type("qqzzunknown"), None);
        assert_eq!(file_type(""), None);
        assert!(file_type("o").is_some_and(|t| !t.previews), "object code: {:?}", file_type("o"));
    }
}
