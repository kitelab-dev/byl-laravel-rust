use std::str::FromStr;

use laravel::time::{Timestamp, civil, tz};
use serde_json::Value;

/// Lenient reads from a JSON object, like the PHP SDK's `fromArray`: Byl sends decimals as
/// strings, some ids as strings, and adds fields over time, so a value of an unexpected shape
/// reads as `None` instead of failing the whole response.
#[derive(Clone, Copy)]
pub(crate) struct Fields<'a>(pub &'a Value);

impl<'a> Fields<'a> {
    /// The value at a dot-separated path; `null` reads as missing.
    pub fn get(self, path: &str) -> Option<&'a Value> {
        path.split('.')
            .try_fold(self.0, |value, key| value.get(key))
            .filter(|value| !value.is_null())
    }

    pub fn int(self, path: &str) -> Option<i64> {
        int(self.get(path)?)
    }

    pub fn int_of(self, paths: &[&str]) -> Option<i64> {
        paths.iter().find_map(|path| self.int(path))
    }

    pub fn number(self, path: &str) -> Option<f64> {
        number(self.get(path)?)
    }

    /// A string, or a number or boolean written as one.
    pub fn string(self, path: &str) -> Option<String> {
        string(self.get(path)?)
    }

    pub fn string_of(self, paths: &[&str]) -> Option<String> {
        paths.iter().find_map(|path| self.string(path))
    }

    /// PHP's `(bool)` cast: missing, `false`, `0`, `""` and `"0"` are false.
    pub fn bool(self, path: &str) -> bool {
        match self.get(path) {
            None | Some(Value::Null) => false,
            Some(Value::Bool(value)) => *value,
            Some(Value::Number(number)) => number.as_f64().is_some_and(|number| number != 0.0),
            Some(Value::String(text)) => !text.is_empty() && text != "0",
            Some(Value::Array(items)) => !items.is_empty(),
            Some(Value::Object(_)) => true,
        }
    }

    /// A boolean when the field is there, `None` when it isn't.
    pub fn optional_bool(self, path: &str) -> Option<bool> {
        self.get(path).map(|_| self.bool(path))
    }

    pub fn date(self, path: &str) -> Option<Timestamp> {
        date(self.get(path)?.as_str()?)
    }

    pub fn date_of(self, paths: &[&str]) -> Option<Timestamp> {
        paths.iter().find_map(|path| self.date(path))
    }

    /// A known enum value; an unknown one reads as `None`.
    pub fn parse<T: FromStr>(self, path: &str) -> Option<T> {
        self.get(path)?.as_str()?.parse().ok()
    }

    pub fn object(self, path: &str) -> Option<&'a Value> {
        self.get(path).filter(|value| value.is_object())
    }

    /// The objects of an array, skipping anything else.
    pub fn objects(self, path: &str) -> impl Iterator<Item = &'a Value> {
        self.get(path)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|item| item.is_object())
    }

    /// A string-to-string map; Byl always sends `metadata` as a JSON object.
    pub fn metadata(self, path: &str) -> std::collections::BTreeMap<String, String> {
        self.object(path)
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(key, value)| Some((key.clone(), scalar(value)?)))
            .collect()
    }
}

pub(crate) fn int(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_i64().or_else(|| number.as_f64().map(|float| float as i64)),
        Value::String(text) => text
            .trim()
            .parse::<i64>()
            .ok()
            .or_else(|| text.trim().parse::<f64>().ok().map(|float| float as i64)),
        _ => None,
    }
}

pub(crate) fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

pub(crate) fn string(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(_) | Value::Bool(_) => scalar(value),
        _ => None,
    }
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(if *flag { "1" } else { "" }.to_owned()),
        _ => None,
    }
}

/// An ISO 8601 instant (`2026-12-09T03:00:00.000000Z`), or a date and time without an offset,
/// read as UTC like Laravel's default timezone.
pub(crate) fn date(text: &str) -> Option<Timestamp> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(timestamp) = text.parse::<Timestamp>() {
        return Some(timestamp);
    }
    if let Ok(datetime) = text.parse::<civil::DateTime>() {
        return tz::TimeZone::UTC.to_timestamp(datetime).ok();
    }

    let date = text.parse::<civil::Date>().ok()?;

    tz::TimeZone::UTC.to_timestamp(date.at(0, 0, 0, 0)).ok()
}

/// `{ "key": value }` without its `null` values, like PHP's `array_filter`.
pub(crate) fn compact(pairs: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    Value::Object(
        pairs
            .into_iter()
            .filter(|(_, value)| !value.is_null())
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}
