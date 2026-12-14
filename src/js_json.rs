use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyOrder {
    Preserve,
    Sorted,
}

fn key_index(key: &str) -> u32 {
    key.parse::<u32>()
        .ok()
        .filter(|index| index.to_string() == key)
        .unwrap_or(u32::MAX)
}

pub(crate) fn write_string(value: &str, output: &mut String) {
    output.push_str(&serde_json::to_string(value).expect("JSON string serializes"));
}

pub(crate) fn write(value: &Value, output: &mut String, order: KeyOrder) {
    match value {
        Value::Null => output.push_str("null"),
        Value::Bool(value) => output.push_str(if *value { "true" } else { "false" }),
        Value::Number(value) => {
            let number = value.as_f64().expect("finite JSON number");
            output.push_str(ryu_js::Buffer::new().format_finite(number));
        }
        Value::String(value) => write_string(value, output),
        Value::Array(values) => {
            output.push('[');
            for (index, item) in values.iter().enumerate() {
                if index != 0 {
                    output.push(',');
                }
                write(item, output, order);
            }
            output.push(']');
        }
        Value::Object(values) => {
            output.push('{');
            // JavaScript enumerates array indices first, even after sorting an object's keys.
            let mut entries: Vec<_> = values.iter().collect();
            match order {
                KeyOrder::Preserve => entries.sort_by_key(|(key, _)| key_index(key)),
                KeyOrder::Sorted => entries.sort_by(|(left, _), (right, _)| {
                    key_index(left)
                        .cmp(&key_index(right))
                        .then_with(|| left.encode_utf16().cmp(right.encode_utf16()))
                }),
            }
            for (index, (key, value)) in entries.into_iter().enumerate() {
                if index != 0 {
                    output.push(',');
                }
                write_string(key, output);
                output.push(':');
                write(value, output, order);
            }
            output.push('}');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sorted_objects_keep_javascript_indices_and_utf16_order() {
        let value = json!({"\u{e000}":0, "10":1, "😀":2, "2":3, "z":{"b":4,"a":5}});
        let mut text = String::new();
        write(&value, &mut text, KeyOrder::Sorted);
        assert_eq!(
            text,
            "{\"2\":3,\"10\":1,\"z\":{\"a\":5,\"b\":4},\"😀\":2,\"\u{e000}\":0}"
        );
    }
}
