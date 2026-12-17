//! Firestore REST helpers: typed values -> plain JSON, and paged `runQuery` bodies.

use chrono::DateTime;
use serde_json::{Map, Value, json};

/// Converts one Firestore REST value (`{"stringValue": ..}` etc.) to plain JSON.
/// Timestamps stay RFC3339 strings; references stay full document names.
pub fn decode_value(v: &Value) -> Value {
    let Some((kind, inner)) = v.as_object().and_then(|o| o.iter().next()) else {
        return Value::Null;
    };
    match kind.as_str() {
        "integerValue" => inner
            .as_str()
            .and_then(|s| s.parse::<i64>().ok())
            .map_or(Value::Null, Value::from),
        "mapValue" => decode_fields(inner.get("fields")),
        "arrayValue" => Value::Array(
            inner
                .get("values")
                .and_then(Value::as_array)
                .map(|vs| vs.iter().map(decode_value).collect())
                .unwrap_or_default(),
        ),
        "nullValue" => Value::Null,
        // stringValue, booleanValue, doubleValue, timestampValue, referenceValue, bytesValue, geoPointValue
        _ => inner.clone(),
    }
}

fn decode_fields(fields: Option<&Value>) -> Value {
    let mut out = Map::new();
    if let Some(f) = fields.and_then(Value::as_object) {
        for (k, v) in f {
            out.insert(k.clone(), decode_value(v));
        }
    }
    Value::Object(out)
}

/// A Firestore REST document as a plain object, plus `_name` (full path) and `_id` (last segment).
pub fn decode_doc(doc: &Value) -> Value {
    let mut out = decode_fields(doc.get("fields"));
    if let (Some(name), Some(o)) = (doc.get("name").and_then(Value::as_str), out.as_object_mut()) {
        o.insert("_id".into(), name.rsplit('/').next().unwrap_or(name).into());
        o.insert("_name".into(), name.into());
    }
    out
}

/// Unix millis from an RFC3339 string, `{_seconds,_nanoseconds}` (callable JSON)
/// or `{seconds,nanoseconds}` (SDK cache shape).
pub fn timestamp_ms(v: &Value) -> Option<i64> {
    if let Some(s) = v.as_str() {
        return DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|d| d.timestamp_millis());
    }
    let secs = v.get("_seconds").or_else(|| v.get("seconds"))?.as_i64()?;
    let nanos = v
        .get("_nanoseconds")
        .or_else(|| v.get("nanoseconds"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    Some(secs * 1000 + nanos / 1_000_000)
}

/// Position after the last document of a page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub date_rfc3339: String,
    pub doc_name: String,
}

/// `runQuery` body: newest first by `order_field`, ties broken by document name
/// so two docs with the same timestamp never fall between pages. `eq` keeps only documents whose
/// `field` equals the given string.
pub fn ordered_query(
    collection: &str,
    order_field: &str,
    limit: u32,
    after: Option<&Cursor>,
    eq: Option<(&str, &str)>,
) -> Value {
    let mut sq = json!({
        "from": [{"collectionId": collection}],
        "orderBy": [
            {"field": {"fieldPath": order_field}, "direction": "DESCENDING"},
            {"field": {"fieldPath": "__name__"}, "direction": "DESCENDING"}
        ],
        "limit": limit
    });
    if let Some((field, value)) = eq {
        sq["where"] = json!({"fieldFilter": {"field": {"fieldPath": field}, "op": "EQUAL",
            "value": {"stringValue": value}}});
    }
    if let Some(c) = after {
        sq["startAt"] = json!({"before": false, "values": [
            {"timestampValue": c.date_rfc3339}, {"referenceValue": c.doc_name}]});
    }
    json!({"structuredQuery": sq})
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn decodes_nested_firestore_values() {
        let doc = json!({"name": "projects/p/databases/locket/documents/history/u1/entries/m9",
        "fields": {
            "caption": {"stringValue": "hi"},
            "n": {"integerValue": "42"},
            "date": {"timestampValue": "2026-12-10T01:02:03.500Z"},
            "gone": {"nullValue": null},
            "m": {"mapValue": {"fields": {"b": {"booleanValue": true}}}},
            "a": {"arrayValue": {"values": [{"doubleValue": 1.5}]}},
            "empty": {"arrayValue": {}}
        }});
        assert_eq!(
            decode_doc(&doc),
            json!({"_id": "m9",
            "_name": "projects/p/databases/locket/documents/history/u1/entries/m9", "caption": "hi", "n": 42,
            "date": "2026-12-10T01:02:03.500Z", "gone": null, "m": {"b": true},
            "a": [1.5], "empty": []})
        );
    }

    #[test]
    fn timestamp_ms_accepts_three_shapes() {
        assert_eq!(
            timestamp_ms(&json!("2026-12-10T00:00:00Z")),
            Some(1_796_860_800_000)
        );
        assert_eq!(
            timestamp_ms(&json!({"_seconds": 10, "_nanoseconds": 5_000_000})),
            Some(10_005)
        );
        assert_eq!(
            timestamp_ms(&json!({"seconds": 10, "nanoseconds": 0})),
            Some(10_000)
        );
        assert_eq!(timestamp_ms(&json!("garbage")), None);
    }

    #[test]
    fn ordered_query_with_author_filter() {
        let q = ordered_query("entries", "date", 24, None, Some(("user", "f1")));
        assert_eq!(
            q["structuredQuery"]["where"],
            json!({"fieldFilter": {"field": {"fieldPath": "user"}, "op": "EQUAL",
                "value": {"stringValue": "f1"}}})
        );
        assert_eq!(
            q["structuredQuery"]["orderBy"][0]["field"]["fieldPath"],
            "date"
        );
        assert!(
            ordered_query("entries", "date", 24, None, None)["structuredQuery"]
                .get("where")
                .is_none()
        );
    }

    #[test]
    fn history_query_cursor_has_date_and_name() {
        let c = Cursor {
            date_rfc3339: "2026-12-10T00:00:00Z".into(),
            doc_name: "projects/p/databases/locket/documents/history/u/entries/m1".into(),
        };
        let q = ordered_query("entries", "date", 24, Some(&c), None);
        let sq = &q["structuredQuery"];
        assert_eq!(sq["from"][0]["collectionId"], "entries");
        assert_eq!(
            sq["orderBy"][0],
            json!({"field": {"fieldPath": "date"}, "direction": "DESCENDING"})
        );
        assert_eq!(
            sq["orderBy"][1],
            json!({"field": {"fieldPath": "__name__"}, "direction": "DESCENDING"})
        );
        assert_eq!(sq["limit"], 24);
        assert_eq!(
            sq["startAt"],
            json!({"before": false, "values": [
            {"timestampValue": "2026-12-10T00:00:00Z"}, {"referenceValue": c.doc_name}]})
        );
        assert!(
            ordered_query("entries", "date", 24, None, None)["structuredQuery"]
                .get("startAt")
                .is_none()
        );
    }
}
