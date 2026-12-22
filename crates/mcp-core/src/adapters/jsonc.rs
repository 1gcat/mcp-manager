use serde_json::Value;

use crate::error::{AppError, AppResult};

/// Parse JSON that may include JSONC-style `//` / `/* */` comments and trailing commas
/// (common in Cursor / VS Code style config files).
pub fn parse_value(raw: &str) -> AppResult<Value> {
    let cleaned = strip_jsonc(raw);
    serde_json::from_str(&cleaned).map_err(AppError::from)
}

pub fn strip_jsonc(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let mut in_string = false;
    let mut escape = false;

    while i < bytes.len() {
        let b = bytes[i];

        if in_string {
            out.push(b);
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }

        // Line comment
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        // Block comment
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = i.saturating_add(2).min(bytes.len());
            continue;
        }

        if b == b'"' {
            in_string = true;
            out.push(b'"');
            i += 1;
            continue;
        }

        // Trailing comma before } or ]
        if b == b',' {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            // Also skip comments between comma and closer
            loop {
                if j + 1 < bytes.len() && bytes[j] == b'/' && bytes[j + 1] == b'/' {
                    j += 2;
                    while j < bytes.len() && bytes[j] != b'\n' {
                        j += 1;
                    }
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    continue;
                }
                if j + 1 < bytes.len() && bytes[j] == b'/' && bytes[j + 1] == b'*' {
                    j += 2;
                    while j + 1 < bytes.len() && !(bytes[j] == b'*' && bytes[j + 1] == b'/') {
                        j += 1;
                    }
                    j = j.saturating_add(2).min(bytes.len());
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    continue;
                }
                break;
            }
            if j < bytes.len() && (bytes[j] == b'}' || bytes[j] == b']') {
                i += 1;
                continue;
            }
        }

        out.push(b);
        i += 1;
    }

    String::from_utf8(out).expect("strip_jsonc preserves UTF-8 boundaries")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_trailing_comma_in_object() {
        let v = parse_value(r#"{ "a": 1, "b": { "c": 2, }, }"#).unwrap();
        assert_eq!(v["a"], 1);
        assert_eq!(v["b"]["c"], 2);
    }

    #[test]
    fn accepts_trailing_comma_in_array() {
        let v = parse_value(r#"{ "args": ["x", "y",] }"#).unwrap();
        assert_eq!(v["args"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn strips_line_and_block_comments() {
        let v = parse_value(
            r#"
            {
              // comment
              "a": 1, /* block */
              "b": 2,
            }
            "#,
        )
        .unwrap();
        assert_eq!(v["a"], 1);
        assert_eq!(v["b"], 2);
    }

    #[test]
    fn keeps_commas_inside_strings() {
        let v = parse_value(r#"{ "msg": "hello, world", }"#).unwrap();
        assert_eq!(v["msg"], "hello, world");
    }

    #[test]
    fn preserves_utf8_in_strings_and_skips_utf8_comments() {
        let v = parse_value("{\n// 中文注释\n\"msg\": \"你好，世界\", /* 块注释 */ }\n").unwrap();
        assert_eq!(v["msg"], "你好，世界");
    }
}
