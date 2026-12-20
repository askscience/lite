//! The value type of LiteAura's database layer, for builds without the `db`
//! feature: the helpers in `util` take it.

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Int(i64),
    Text(String),
    Blob(Vec<u8>),
}

impl Value {
    pub fn text(s: impl Into<String>) -> Self {
        Value::Text(s.into())
    }
    pub fn blob(b: Vec<u8>) -> Self {
        Value::Blob(b)
    }
}
