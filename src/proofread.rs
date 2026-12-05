//! Corrects speech-recognition slips in the source transcript, before it is translated or summarized.

use std::sync::Mutex;

use anyhow::Result;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::claude::{Llm, ask, schema_for};
use crate::domain::{Segment, Transcript};
use crate::translate::{Line, MAX_CHARS, MAX_SEGMENTS, batches, run_parallel};

const SYSTEM_PROMPT: &str = "You correct speech-recognition errors in a video transcript in {language}.
The input is a JSON list of lines, each with an index `i` and its `text`. Lines are consecutive speech,
so use neighbouring lines to tell what was meant.
Fix only words or terms that were clearly misheard, such as a Korean transcript giving \"대역복\" for \"대역폭\",
\"무혈성\" for \"무결성\", or \"제 요청\" for \"재요청\" when the context means a re-request.
Keep the wording, spacing, punctuation and tone of everything else. Never summarize, merge, split or reorder lines,
and never rewrite a line that is already correct.
Return only the lines you changed, each with its `index` (the line's `i`) and the full corrected `text`.
Return an empty list when nothing needs fixing.";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Fix {
    /// The `i` of the corrected line.
    pub index: usize,
    /// The full corrected text of that line.
    pub text: String,
}

/// The changed segments only; this is what the stage caches.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
pub struct TranscriptFixes {
    pub fixes: Vec<Fix>,
}

fn system_prompt(transcript: &Transcript) -> String {
    let language = transcript.language.parse::<crate::lang::LangCode>().map_or_else(|_| transcript.language.clone(), |l| l.english_name());
    SYSTEM_PROMPT.replace("{language}", &language)
}

/// The prompt for one batch: its lines as JSON.
fn batch_prompt(segments: &[Segment], indices: &[usize]) -> Result<String> {
    let input: Vec<Line> = indices.iter().map(|&i| Line { i, text: segments[i].text.clone() }).collect();
    Ok(serde_json::to_string(&input)?)
}

/// A rough token count made on this computer, without calling Claude.
///
/// Claude's tokenizer is not public, so this uses a fixed rule: ASCII text at about four
/// characters per token, and every other character (Hangul, kana, CJK, accented letters)
/// as one token. It has not been checked against real token counts.
pub fn estimate_tokens(text: &str) -> usize {
    let (ascii, other) = text.chars().fold((0usize, 0usize), |(a, o), c| if c.is_ascii() { (a + 1, o) } else { (a, o + 1) });
    ascii.div_ceil(4) + other
}

/// What the proofreading stage will send, estimated before any call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Estimate {
    /// Claude calls, one per batch.
    pub calls: usize,
    /// System prompt, JSON schema and batch lines, summed over all calls.
    pub input_tokens: usize,
    /// The answer if every line needed fixing; real answers hold only the changed lines.
    pub max_output_tokens: usize,
}

impl Estimate {
    pub fn describe(&self) -> String {
        format!(
            "교정 예상(로컬 추정, 실제와 다를 수 있음): Claude 호출 {}번, 입력 약 {}토큰, 출력 최대 약 {}토큰",
            self.calls, self.input_tokens, self.max_output_tokens
        )
    }
}

/// Estimate the proofreading calls for `transcript` with [`estimate_tokens`].
pub fn estimate(transcript: &Transcript) -> Result<Estimate> {
    let fixed = estimate_tokens(&system_prompt(transcript)) + estimate_tokens(&schema_for::<TranscriptFixes>().to_string());
    let segments = &transcript.segments;
    let groups = batches(segments, MAX_SEGMENTS, MAX_CHARS);
    let mut est = Estimate { calls: groups.len(), input_tokens: 0, max_output_tokens: 0 };
    for indices in &groups {
        est.input_tokens += fixed + estimate_tokens(&batch_prompt(segments, indices)?);
        let all_fixed: Vec<Fix> = indices.iter().map(|&i| Fix { index: i, text: segments[i].text.clone() }).collect();
        est.max_output_tokens += estimate_tokens(&serde_json::to_string(&TranscriptFixes { fixes: all_fixed })?);
    }
    Ok(est)
}

/// Ask for corrections to each batch of segments.
pub fn find_fixes(llm: &dyn Llm, transcript: &Transcript) -> Result<TranscriptFixes> {
    let system = system_prompt(transcript);
    let segments = &transcript.segments;
    let found: Mutex<Vec<Fix>> = Mutex::new(vec![]);
    run_parallel(&batches(segments, MAX_SEGMENTS, MAX_CHARS), |indices| {
        let answer: TranscriptFixes = ask(llm, &system, &batch_prompt(segments, indices)?, |_| Ok(()))?;
        let mut found = found.lock().unwrap();
        found.extend(answer.fixes.into_iter().filter(|f| indices.contains(&f.index)));
        Ok(())
    })?;
    let mut fixes = found.into_inner().unwrap();
    fixes.sort_by_key(|f| f.index);
    fixes.dedup_by_key(|f| f.index);
    Ok(TranscriptFixes { fixes })
}

/// The transcript with each fix applied by segment index; out-of-range indexes and blank texts are ignored.
pub fn apply(transcript: &Transcript, fixes: &TranscriptFixes) -> Transcript {
    let mut segments = transcript.segments.clone();
    for fix in fixes.fixes.iter().filter(|f| !f.text.trim().is_empty()) {
        if let Some(seg) = segments.get_mut(fix.index) {
            *seg = Segment { text: fix.text.trim().to_string(), ..seg.clone() };
        }
    }
    Transcript { language: transcript.language.clone(), segments }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude::tests::Scripted;

    fn transcript(texts: &[&str]) -> Transcript {
        let segments = texts.iter().enumerate().map(|(i, t)| Segment { start: i as f64, end: i as f64 + 1.0, text: (*t).into() }).collect();
        Transcript { language: "ko".into(), segments }
    }

    #[test]
    fn corrects_only_the_lines_the_model_returns() {
        let t = transcript(&["대역복이 넓다", "그대로 둔다", "제 요청을 보낸다"]);
        let llm = Scripted::new(&[r#"{"fixes":[{"index":0,"text":"대역폭이 넓다"},{"index":2,"text":"재요청을 보낸다"}]}"#]);
        let fixes = find_fixes(&llm, &t).unwrap();
        assert_eq!(fixes.fixes.len(), 2);
        let fixed = apply(&t, &fixes);
        let texts: Vec<&str> = fixed.segments.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts, ["대역폭이 넓다", "그대로 둔다", "재요청을 보낸다"]);
        assert_eq!(fixed.segments[2].start, 2.0, "timestamps are kept");
        assert!(llm.prompts.lock().unwrap()[0].contains(r#""i":2"#));
    }

    #[test]
    fn ignores_out_of_range_and_blank_fixes() {
        let t = transcript(&["하나", "둘"]);
        let fixes = TranscriptFixes {
            fixes: vec![Fix { index: 9, text: "x".into() }, Fix { index: 0, text: " ".into() }, Fix { index: 1, text: "둘!".into() }],
        };
        assert_eq!(apply(&t, &fixes), transcript(&["하나", "둘!"]));
    }

    #[test]
    fn drops_fixes_for_lines_outside_the_batch() {
        let t = transcript(&["하나"]);
        let llm = Scripted::new(&[r#"{"fixes":[{"index":5,"text":"x"}]}"#]);
        assert!(find_fixes(&llm, &t).unwrap().fixes.is_empty());
    }

    #[test]
    fn schema_is_closed_with_both_fields_required() {
        let schema = crate::claude::schema_for::<TranscriptFixes>();
        let fix = &schema["properties"]["fixes"]["items"];
        assert_eq!(fix["additionalProperties"], false);
        assert_eq!(fix["required"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn token_estimate_counts_ascii_by_four_and_other_characters_by_one() {
        assert_eq!(estimate_tokens(""), 0);
        assert_eq!(estimate_tokens("abcd"), 1);
        assert_eq!(estimate_tokens("abcde"), 2);
        assert_eq!(estimate_tokens("대역폭"), 3);
        assert_eq!(estimate_tokens("ab 대역"), 3);
    }

    /// Records the system prompt, prompt and schema of every call.
    struct Recorder(Mutex<Vec<(String, String, String)>>);

    impl Llm for Recorder {
        fn complete(&self, system: &str, prompt: &str, schema: &serde_json::Value) -> Result<String> {
            self.0.lock().unwrap().push((system.into(), prompt.into(), schema.to_string()));
            Ok(r#"{"fixes":[]}"#.into())
        }
    }

    #[test]
    fn the_estimate_covers_exactly_what_is_sent() {
        let texts: Vec<String> = (0..MAX_SEGMENTS + 1).map(|i| format!("{i}번째 줄 text")).collect();
        let t = transcript(&texts.iter().map(String::as_str).collect::<Vec<_>>());
        let est = estimate(&t).unwrap();
        let llm = Recorder(Mutex::new(vec![]));
        find_fixes(&llm, &t).unwrap();
        let sent = llm.0.into_inner().unwrap();
        assert_eq!(est.calls, 2, "{} lines make two batches", MAX_SEGMENTS + 1);
        assert_eq!(est.calls, sent.len());
        let input: usize = sent.iter().map(|(s, p, schema)| estimate_tokens(s) + estimate_tokens(p) + estimate_tokens(schema)).sum();
        assert_eq!(est.input_tokens, input);
        let lines: usize = texts.iter().map(|t| estimate_tokens(t)).sum();
        assert!(est.max_output_tokens > lines, "every line's text fits in the upper bound");
        assert!(est.describe().contains("호출 2번"), "{}", est.describe());
    }

    #[test]
    fn an_empty_answer_changes_nothing() {
        let t = transcript(&["하나"]);
        let llm = Scripted::new(&[r#"{"fixes":[]}"#]);
        assert_eq!(apply(&t, &find_fixes(&llm, &t).unwrap()), t);
    }
}
