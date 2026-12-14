//! Writing typed values back into the object they were read from, so keys
//! keep their order and unknown keys survive.

use crate::json::{Json, Object};

/// The object to write: each key of `original` in its place, with the
/// current value of the keys a type owns (`None` drops the key) and the
/// other keys as read; owned keys the original lacked go last, sorted (as
/// nbformat sorts keys).
pub(crate) fn merge(original: &Object, owned: Vec<(&'static str, Option<Json>)>) -> Object {
    let mut owned = owned;
    let mut out = Vec::with_capacity(original.len() + owned.len());
    for (key, value) in original.iter() {
        match owned.iter().position(|(k, _)| *k == key) {
            Some(index) => {
                if let Some(value) = owned.remove(index).1 {
                    out.push((key.to_string(), value));
                }
            }
            None => out.push((key.to_string(), value.clone())),
        }
    }
    owned.sort_by_key(|(k, _)| *k);
    out.extend(
        owned
            .into_iter()
            .filter_map(|(k, v)| v.map(|v| (k.to_string(), v))),
    );
    Object(out)
}

/// The string at `key`.
pub(crate) fn string(object: &Object, key: &str) -> Option<String> {
    object.get(key)?.as_str().map(str::to_string)
}

/// The object at `key`, or an empty one.
pub(crate) fn object(object: &Object, key: &str) -> Object {
    object
        .get(key)
        .and_then(Json::as_object)
        .cloned()
        .unwrap_or_default()
}

/// A count that may be `null`.
pub(crate) fn count(object: &Object, key: &str) -> Option<u64> {
    object.get(key)?.as_u64()
}

pub(crate) fn count_json(count: Option<u64>) -> Json {
    count.map(Json::from).unwrap_or(Json::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_order_and_unknown_keys() {
        let original = Object(vec![
            ("b".into(), Json::from(1)),
            ("x".into(), Json::from("keep")),
            ("a".into(), Json::from(2)),
        ]);
        let merged = merge(
            &original,
            vec![
                ("a", Some(Json::from(20))),
                ("b", None),
                ("c", Some(Json::from(3))),
            ],
        );
        let keys: Vec<_> = merged.keys().collect();
        assert_eq!(keys, ["x", "a", "c"]);
        assert_eq!(merged.get("a"), Some(&Json::from(20)));
    }
}
