//! Reading tool arguments the way LiteAura's tools read their params
//! (`ParamHelpers`): a missing key or a value of another type is `None`, so a
//! ported tool keeps its defaults and its error messages.

use serde_json::Value;

use crate::server::ToolError;

pub trait Args {
    /// A string value, as given (not trimmed).
    fn param_str(&self, key: &str) -> Option<String>;
    /// The first of several spellings that holds a string (`body`, `content`, `text`).
    fn param_str_any(&self, keys: &[&str]) -> Option<String>;
    fn param_f64(&self, key: &str) -> Option<f64>;
    /// A non-negative integer (as LiteAura: larger values are truncated to 32 bits).
    fn param_u32(&self, key: &str) -> Option<u32>;
    fn param_i64(&self, key: &str) -> Option<i64>;
    fn param_bool(&self, key: &str) -> Option<bool>;
    /// A list of strings: a JSON array of strings, or one comma-separated string.
    fn param_str_list(&self, key: &str) -> Option<Vec<String>>;
    /// A string, else the error "`key` required".
    fn require_str(&self, key: &str) -> Result<String, ToolError>;
    fn require_f64(&self, key: &str) -> Result<f64, ToolError>;
}

impl Args for Value {
    fn param_str(&self, key: &str) -> Option<String> {
        self.get(key).and_then(Value::as_str).map(String::from)
    }

    fn param_str_any(&self, keys: &[&str]) -> Option<String> {
        keys.iter().find_map(|k| self.param_str(k))
    }

    fn param_f64(&self, key: &str) -> Option<f64> {
        self.get(key).and_then(Value::as_f64)
    }

    fn param_u32(&self, key: &str) -> Option<u32> {
        self.get(key).and_then(Value::as_u64).map(|n| n as u32)
    }

    fn param_i64(&self, key: &str) -> Option<i64> {
        self.get(key).and_then(Value::as_i64)
    }

    fn param_bool(&self, key: &str) -> Option<bool> {
        self.get(key).and_then(Value::as_bool)
    }

    fn param_str_list(&self, key: &str) -> Option<Vec<String>> {
        match self.get(key)? {
            Value::Array(items) => Some(items.iter().filter_map(Value::as_str).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()),
            Value::String(s) => Some(s.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()),
            _ => None,
        }
    }

    fn require_str(&self, key: &str) -> Result<String, ToolError> {
        self.param_str(key).ok_or_else(|| ToolError::new(format!("{key} required")))
    }

    fn require_f64(&self, key: &str) -> Result<f64, ToolError> {
        self.param_f64(key).ok_or_else(|| ToolError::new(format!("{key} required")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn strict_types_like_liteaura() {
        let a = json!({"s": "x", "n": 5, "f": 1.5, "b": true, "neg": -3, "l": ["a", " b ", ""], "c": "a, b,"});
        assert_eq!(a.param_str("s").as_deref(), Some("x"));
        assert_eq!(a.param_str("n"), None);
        assert_eq!(a.param_u32("n"), Some(5));
        assert_eq!(a.param_u32("s"), None);
        assert_eq!(a.param_u32("neg"), None);
        assert_eq!(a.param_i64("neg"), Some(-3));
        assert_eq!(a.param_f64("f"), Some(1.5));
        assert_eq!(a.param_bool("b"), Some(true));
        assert_eq!(a.param_str_list("l"), Some(vec!["a".into(), "b".into()]));
        assert_eq!(a.param_str_list("c"), Some(vec!["a".into(), "b".into()]));
        assert_eq!(a.param_str_any(&["missing", "s"]).as_deref(), Some("x"));
        assert_eq!(a.require_str("nope").unwrap_err().message(), "nope required");
    }
}
