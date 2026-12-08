//! A buffer in a view tree (a Canvas image's pixels), held as bytes beside the tree, never as
//! text inside it: the tree names it `{ "image": <SHA-256 of the bytes, hex> }`, and the
//! renderer reads the bytes here by that key. The registry holds each image weakly; a view node
//! whose properties name an image holds it ([`held_in`]), so the bytes live as long as a node
//! draws them, and the runtime holds what it just converted until the tree takes it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

use serde_json::Value as Json;
use sha2::{Digest, Sha256};

static IMAGES: Mutex<Option<HashMap<String, Weak<[u8]>>>> = Mutex::new(None);

/// The key of `bytes`: the SHA-256 of them in lowercase hex, as WheelLuau's `CanvasImages` writes it.
pub fn key_of(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Keep `bytes` under their key and return both; the same bytes already held are shared.
pub fn put(bytes: &[u8]) -> (String, Arc<[u8]>) {
    let key = key_of(bytes);
    let mut guard = IMAGES.lock().unwrap();
    let map = guard.get_or_insert_with(HashMap::new);
    if let Some(held) = map.get(&key).and_then(Weak::upgrade) {
        return (key, held);
    }
    map.retain(|_, w| w.strong_count() > 0);
    let held: Arc<[u8]> = Arc::from(bytes);
    map.insert(key.clone(), Arc::downgrade(&held));
    (key, held)
}

/// The bytes under `key`, while something holds them.
pub fn get(key: &str) -> Option<Arc<[u8]>> {
    IMAGES.lock().unwrap().as_ref()?.get(key)?.upgrade()
}

/// The key a `drawImage` argument names: `{ "image": <key> }`.
pub fn key_in(value: &Json) -> Option<&str> {
    match value {
        Json::Object(o) if o.len() == 1 => o.get("image")?.as_str(),
        _ => None,
    }
}

/// Every image `value` names anywhere inside it, held: what a view node keeps for its properties.
pub fn held_in<'a>(values: impl IntoIterator<Item = &'a Json>) -> Vec<Arc<[u8]>> {
    fn walk(v: &Json, out: &mut Vec<Arc<[u8]>>) {
        if let Some(bytes) = key_in(v).and_then(get) {
            out.push(bytes);
            return;
        }
        match v {
            Json::Array(a) => a.iter().for_each(|v| walk(v, out)),
            Json::Object(o) => o.values().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for v in values {
        walk(v, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_lives_while_something_holds_it_and_is_named_by_its_bytes() {
        let (key, held) = put(b"\x01\x02\x03\x04");
        assert_eq!(key, key_of(b"\x01\x02\x03\x04"));
        assert_eq!(key.len(), 64);
        let (again, shared) = put(b"\x01\x02\x03\x04");
        assert_eq!(again, key);
        assert!(Arc::ptr_eq(&held, &shared), "the same bytes are kept once");
        let tree = serde_json::json!({"commands": [["drawImage", {"image": key}, 1, 1, 0, 0, 1, 1]]});
        let kept = held_in([&tree]);
        assert_eq!(kept.len(), 1);
        drop((held, shared));
        assert!(get(&key).is_some(), "a node holding it keeps it");
        drop(kept);
        assert!(get(&key).is_none(), "nothing holds it, so it is gone");
    }
}
