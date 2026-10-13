//! Conversion between plain JSON and WebDriver BiDi's typed script values.

use serde_json::{Map, Value, json};

/// Turns a BiDi RemoteValue into plain JSON. `node` renders a DOM node (usually as a ref).
/// Values JSON cannot hold become strings: "NaN", "123n", "[function]".
pub fn to_json(remote: &Value, node: &mut dyn FnMut(&Value) -> Value) -> Value {
    let value = &remote["value"];
    match remote["type"].as_str().unwrap_or_default() {
        "undefined" | "null" => Value::Null,
        "string" | "boolean" | "number" => value.clone(),
        "bigint" => json!(format!("{}n", value.as_str().unwrap_or_default())),
        "date" => value.clone(),
        "regexp" => json!(format!(
            "/{}/{}",
            value["pattern"].as_str().unwrap_or_default(),
            value["flags"].as_str().unwrap_or_default()
        )),
        "array" | "set" | "nodelist" | "htmlcollection" => {
            Value::Array(items(value).iter().map(|v| to_json(v, node)).collect())
        }
        "object" | "map" => {
            let mut object = Map::new();
            for pair in items(value) {
                let key = match &pair[0] {
                    Value::String(key) => key.clone(),
                    remote => match to_json(remote, node) {
                        Value::String(key) => key,
                        other => other.to_string(),
                    },
                };
                object.insert(key, to_json(&pair[1], node));
            }
            Value::Object(object)
        }
        "node" => node(remote),
        other => json!(format!("[{other}]")),
    }
}

fn items(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

/// Turns plain JSON into a BiDi LocalValue for script arguments.
pub fn to_local(value: &Value) -> Value {
    match value {
        Value::Null => json!({"type": "null"}),
        Value::Bool(b) => json!({"type": "boolean", "value": b}),
        Value::Number(n) => json!({"type": "number", "value": n}),
        Value::String(s) => json!({"type": "string", "value": s}),
        Value::Array(items) => json!({"type": "array", "value": items.iter().map(to_local).collect::<Vec<_>>()}),
        Value::Object(object) => {
            let pairs: Vec<Value> = object.iter().map(|(k, v)| json!([k, to_local(v)])).collect();
            json!({"type": "object", "value": pairs})
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_object() {
        // Shape captured from Firefox 157.
        let remote = json!({"type": "object", "value": [
            ["a", {"type": "number", "value": 1}],
            ["b", {"type": "array", "value": [{"type": "string", "value": "x"}, {"type": "object", "value": [["c", {"type": "null"}]]}]}],
            ["d", {"type": "undefined"}],
            ["e", {"type": "map", "value": [[{"type": "number", "value": 1}, {"type": "number", "value": 2}]]}],
            ["f", {"type": "node", "sharedId": "abc", "value": {"localName": "body"}}],
            ["g", {"type": "number", "value": "NaN"}],
            ["h", {"type": "function"}],
        ]});
        let mut seen = vec![];
        let out = to_json(&remote, &mut |n| {
            seen.push(n["sharedId"].clone());
            json!("e1")
        });
        assert_eq!(
            out,
            json!({"a": 1, "b": ["x", {"c": null}], "d": null, "e": {"1": 2}, "f": "e1", "g": "NaN", "h": "[function]"})
        );
        assert_eq!(seen, [json!("abc")]);
    }

    #[test]
    fn local_round_shape() {
        assert_eq!(
            to_local(&json!({"k": [1, "s", null, true]})),
            json!({"type": "object", "value": [["k", {"type": "array", "value": [
                {"type": "number", "value": 1}, {"type": "string", "value": "s"}, {"type": "null"}, {"type": "boolean", "value": true}
            ]}]]})
        );
    }
}
