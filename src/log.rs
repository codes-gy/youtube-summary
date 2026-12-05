//! Structured logs for `ytdoc serve`: one JSON object per line on stderr.

use serde_json::{Value, json};

/// One log line: `ts` (UTC, RFC 3339 with milliseconds), `level` and `event` first, then `fields`.
/// A field named `ts`, `level` or `event` cannot replace those three.
pub fn line_at(ts: chrono::DateTime<chrono::Utc>, level: &str, event: &str, fields: Value) -> String {
    let ts = ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let mut out = format!(r#"{{"ts":{},"level":{},"event":{}"#, json!(ts), json!(level), json!(event));
    if let Value::Object(fields) = fields {
        for (key, value) in fields.iter().filter(|(k, _)| !FIXED.contains(&k.as_str())) {
            out.push_str(&format!(",{}:{value}", json!(key)));
        }
    }
    out.push('}');
    out
}

const FIXED: [&str; 3] = ["ts", "level", "event"];

pub fn info(event: &str, fields: Value) {
    eprintln!("{}", line_at(chrono::Utc::now(), "info", event, fields));
}

pub fn warn(event: &str, fields: Value) {
    eprintln!("{}", line_at(chrono::Utc::now(), "warn", event, fields));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at() -> chrono::DateTime<chrono::Utc> {
        "2026-12-05T01:02:03.456Z".parse().unwrap()
    }

    #[test]
    fn a_line_is_one_json_object_with_time_level_and_event() {
        let line = line_at(at(), "info", "job_finished", json!({ "job_id": 7, "state": "done" }));
        assert!(!line.contains('\n'));
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["ts"], "2026-12-05T01:02:03.456Z");
        assert_eq!(v["level"], "info");
        assert_eq!(v["event"], "job_finished");
        assert_eq!(v["job_id"], 7);
        assert_eq!(v["state"], "done");
        assert!(line.starts_with(r#"{"ts":"#), "time comes first: {line}");
    }

    #[test]
    fn fields_cannot_overwrite_the_fixed_keys() {
        let v: Value = serde_json::from_str(&line_at(at(), "warn", "real", json!({ "event": "fake", "level": "x" }))).unwrap();
        assert_eq!(v["event"], "real");
        assert_eq!(v["level"], "warn");
    }

    #[test]
    fn messages_with_quotes_and_newlines_stay_on_one_line() {
        let line = line_at(at(), "warn", "job_failed", json!({ "error": "a \"b\"\nc" }));
        assert_eq!(line.lines().count(), 1);
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["error"], "a \"b\"\nc");
    }
}
