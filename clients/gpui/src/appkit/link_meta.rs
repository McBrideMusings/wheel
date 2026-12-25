//! A page's title and icon for a link's chip, from LinkPresentation.
use block2::RcBlock;
use futures::channel::oneshot;
use objc2::AnyThread as _;
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage};
use objc2_foundation::{NSData, NSDictionary, NSError, NSString, NSURL};
use objc2_link_presentation::{LPLinkMetadata, LPMetadataProvider};
use std::sync::Mutex;

/// What a page gave: its title, and its icon as PNG.
#[derive(Debug, Default)]
pub struct Meta {
    pub title: Option<String>,
    pub icon: Option<Vec<u8>>,
}

fn png(data: &NSData) -> Option<Vec<u8>> {
    let image = NSImage::initWithData(NSImage::alloc(), data)?;
    let rep = NSBitmapImageRep::imageRepWithData(&*image.TIFFRepresentation()?)?;
    let png = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) }?;
    Some(png.to_vec())
}

/// Load `url`'s page for its title and icon; the answer is empty when it cannot be read.
pub fn fetch(url: &str) -> oneshot::Receiver<Meta> {
    let (tx, rx) = oneshot::channel();
    let Some(address) = NSURL::URLWithString(&NSString::from_str(url)) else { return rx };
    let tx = Mutex::new(Some(tx));
    let provider = unsafe { LPMetadataProvider::new() };
    let held = provider.clone();
    let done = RcBlock::new(move |meta: *mut LPLinkMetadata, _: *mut NSError| {
        // The provider lives until it answers.
        let _ = &held;
        let Some(tx) = tx.lock().unwrap().take() else { return };
        let Some(meta) = (unsafe { meta.as_ref() }) else {
            let _ = tx.send(Meta::default());
            return;
        };
        let title = unsafe { meta.title() }.map(|t| t.to_string());
        let Some(icon) = (unsafe { meta.iconProvider() }) else {
            let _ = tx.send(Meta { title, icon: None });
            return;
        };
        let out = Mutex::new(Some((tx, title)));
        let loaded = RcBlock::new(move |data: *mut NSData, _: *mut NSError| {
            if let Some((tx, title)) = out.lock().unwrap().take() {
                let _ = tx.send(Meta { title, icon: unsafe { data.as_ref() }.and_then(png) });
            }
        });
        unsafe { icon.loadDataRepresentationForTypeIdentifier_completionHandler(&NSString::from_str("public.image"), &loaded) };
    });
    unsafe { provider.startFetchingMetadataForURL_completionHandler(&address, &done) };
    rx
}
