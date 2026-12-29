//! Which files the chooser behind a page's `<input type="file">` lets the person pick.

/// The open panel's allowed types (type identifiers and extensions) for an input's `accept`, as
/// WebKit reports it: the MIME types and extensions it names, and the extensions WebKit knows for
/// them. `identifier` is the system's name for a MIME type. Empty allows every file, which is also
/// the answer when one of the MIME types has no name: a list without it would grey its files out.
pub fn allowed_types(mimes: &[String], extensions: &[String], known: &[String], identifier: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let mut types: Vec<String> = Vec::new();
    for mime in mimes {
        let named = match mime.to_ascii_lowercase().as_str() {
            "image/*" => Some("public.image".into()),
            "video/*" => Some("public.movie".into()),
            "audio/*" => Some("public.audio".into()),
            "text/*" => Some("public.text".into()),
            mime if mime.ends_with("/*") => None,
            mime => identifier(mime),
        };
        let Some(named) = named else { return Vec::new() };
        types.push(named);
    }
    for extension in extensions.iter().chain(known) {
        types.push(extension.trim_start_matches('.').to_owned());
    }
    let mut seen = std::collections::BTreeSet::new();
    types.retain(|t| !t.is_empty() && seen.insert(t.clone()));
    types
}

#[cfg(test)]
mod tests {
    use super::allowed_types;

    fn list(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    /// The system's names, for the one concrete type these cases use.
    fn types(mimes: &[&str], extensions: &[&str], known: &[&str]) -> Vec<String> {
        allowed_types(&list(mimes), &list(extensions), &list(known), |m| (m == "image/jpeg").then(|| "public.jpeg".into()))
    }

    #[test]
    fn mime_types_become_identifiers_beside_webkits_extensions() {
        let got = types(&["video/*", "audio/*", "image/*", "image/jpeg"], &[], &["mkv", "png"]);
        assert_eq!(got, list(&["public.movie", "public.audio", "public.image", "public.jpeg", "mkv", "png"]));
    }

    #[test]
    fn extensions_lose_their_dot_and_repeats() {
        assert_eq!(types(&[], &[".mp4", ".mov"], &["mp4"]), list(&["mp4", "mov"]));
    }

    #[test]
    fn no_accept_or_a_type_with_no_name_allows_every_file() {
        assert!(types(&[], &[], &[]).is_empty());
        for unnamed in ["application/x-thing", "*/*"] {
            assert!(types(&["image/*", unnamed], &[".csv"], &["png"]).is_empty(), "{unnamed}");
        }
    }
}
