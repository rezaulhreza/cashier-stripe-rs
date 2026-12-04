//! A map of request options.

use serde_json::{Map, Value};

use crate::{Error, Result};

/// A map of request options.
///
/// Cashier methods take an options map and merge it over their own defaults.
/// The caller's values always win.
///
/// ```
/// use cashier::{opts, Options};
///
/// let options = opts!({ "name": "Ada" });
/// assert_eq!(options.get("name").unwrap(), "Ada");
/// assert!(Options::new().get("name").is_none());
/// ```
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Options(Map<String, Value>);

impl Options {
    /// Creates an empty options map.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the value for `key`.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.get(key)
    }

    /// Returns whether `key` is set.
    #[must_use]
    pub fn contains_key(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }

    /// Sets `key` to `value` and returns the previous value, if any.
    pub fn insert(&mut self, key: impl Into<String>, value: impl Into<Value>) -> Option<Value> {
        self.0.insert(key.into(), value.into())
    }

    /// Removes `key` and returns its value, if any.
    pub fn remove(&mut self, key: &str) -> Option<Value> {
        self.0.remove(key)
    }

    /// Sets `key` to `value` only when `key` is not set.
    pub fn insert_default(&mut self, key: impl Into<String>, value: impl Into<Value>) {
        self.0.entry(key.into()).or_insert_with(|| value.into());
    }

    /// Builds options from any value that serialises to a JSON object, such as
    /// a struct with `#[derive(Serialize)]`.
    ///
    /// Use this instead of [`opts!`](crate::opts) when a value can fail to
    /// serialise.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidOptions`] when serialisation fails or when the
    /// value does not serialise to a JSON object.
    ///
    /// ```
    /// use cashier::Options;
    ///
    /// let options = Options::try_from_serialize(&serde_json::json!({ "name": "Ada" }))?;
    /// assert_eq!(options.get("name").unwrap(), "Ada");
    /// assert!(Options::try_from_serialize(&5).is_err());
    /// # Ok::<(), cashier::Error>(())
    /// ```
    pub fn try_from_serialize<T: serde::Serialize + ?Sized>(value: &T) -> Result<Options> {
        match serde_json::to_value(value) {
            Ok(Value::Object(map)) => Ok(Options(map)),
            Ok(other) => Err(Error::InvalidOptions(format!(
                "expected a JSON object, got {}",
                json_kind(&other)
            ))),
            Err(e) => Err(Error::InvalidOptions(e.to_string())),
        }
    }

    pub(crate) fn as_map(&self) -> &Map<String, Value> {
        &self.0
    }

    /// Merges these options over `defaults`. Values in `self` win.
    #[must_use]
    pub fn merged_over(self, defaults: Options) -> Options {
        let mut merged = defaults.0;
        merged.extend(self.0);
        Options(merged)
    }
}

impl From<Map<String, Value>> for Options {
    fn from(map: Map<String, Value>) -> Self {
        Self(map)
    }
}

impl IntoIterator for Options {
    type Item = (String, Value);
    type IntoIter = serde_json::map::IntoIter;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

/// Builds [`Options`] from a JSON object literal.
///
/// The macro uses [`serde_json::json!`] and has the same contract.
///
/// # Panics
///
/// Panics if the `Serialize` implementation of an interpolated value fails,
/// for example a map with non-string keys. Use [`Options::try_from_serialize`]
/// when a value can fail to serialise.
///
/// ```
/// let options = cashier::opts!({ "name": "Ada", "metadata": { "plan": "pro" } });
/// assert_eq!(options.get("name").unwrap(), "Ada");
/// ```
#[macro_export]
macro_rules! opts {
    ({ $($tt:tt)* }) => {
        match $crate::__private::serde_json::json!({ $($tt)* }) {
            $crate::__private::serde_json::Value::Object(map) => $crate::Options::from(map),
            // Unreachable: the macro only accepts `{ .. }`, which is always an object.
            _ => $crate::Options::new(),
        }
    };
}

fn json_kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}
