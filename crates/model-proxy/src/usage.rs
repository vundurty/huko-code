//! Reading what an AI call used from the provider's own answer, as it streams
//! past, so spend can be counted without slowing the answer down.
//!
//! Each format reports usage its own way:
//! - Anthropic: `usage` on the message (or on `message_start`'s message, then
//!   `message_delta` when streaming). `input_tokens` leaves out cache reads
//!   and writes, which come separately.
//! - OpenAI chat completions: `usage` with `prompt_tokens` (cache reads
//!   included, in `prompt_tokens_details.cached_tokens`, or DeepSeek's
//!   `prompt_cache_hit_tokens`) and `completion_tokens`. When streaming it only
//!   comes if the request asks (`stream_options.include_usage`), which the
//!   proxy turns on.
//! - OpenAI responses: `usage` on the response (`response.completed` when
//!   streaming), `input_tokens` with cache reads included.
//!
//! The counts only go up during a call, so each field keeps its largest value.

use serde::Serialize;
use serde_json::Value;

/// Which of the three formats an answer is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Wire {
    Anthropic,
    Chat,
    Responses,
}

impl Wire {
    pub fn of_path(path: &str) -> Option<Wire> {
        match path {
            "/v1/messages" | "/v1/messages/count_tokens" => Some(Wire::Anthropic),
            "/v1/chat/completions" => Some(Wire::Chat),
            "/v1/responses" => Some(Wire::Responses),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Tokens {
    /// Input not read from the cache.
    pub input: i64,
    pub output: i64,
    pub cache_read: i64,
    pub cache_write: i64,
}

impl Tokens {
    pub fn any(&self) -> bool {
        self.input + self.output + self.cache_read + self.cache_write > 0
    }
    fn keep_max(&mut self, o: Tokens) {
        self.input = self.input.max(o.input);
        self.output = self.output.max(o.output);
        self.cache_read = self.cache_read.max(o.cache_read);
        self.cache_write = self.cache_write.max(o.cache_write);
    }
}

/// Whole answers bigger than this aren't read for usage (answers are small;
/// this only stops a strange one from using memory).
const MAX_WHOLE: usize = 8 * 1024 * 1024;

pub struct Scanner {
    wire: Wire,
    sse: bool,
    line: Vec<u8>,
    whole: Vec<u8>,
    pub tokens: Tokens,
}

impl Scanner {
    /// `sse`: the answer is a stream of events (`text/event-stream`).
    pub fn new(wire: Wire, sse: bool) -> Scanner {
        Scanner {
            wire,
            sse,
            line: vec![],
            whole: vec![],
            tokens: Tokens::default(),
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        if !self.sse {
            if self.whole.len() + chunk.len() <= MAX_WHOLE {
                self.whole.extend_from_slice(chunk);
            }
            return;
        }
        for &b in chunk {
            if b == b'\n' {
                let line = std::mem::take(&mut self.line);
                self.event_line(&line);
            } else if self.line.len() < MAX_WHOLE {
                self.line.push(b);
            }
        }
    }

    /// Call when the answer has ended.
    pub fn finish(&mut self) {
        if self.sse {
            let line = std::mem::take(&mut self.line);
            self.event_line(&line);
        } else if let Ok(v) = serde_json::from_slice::<Value>(&self.whole) {
            self.take(&v);
        }
    }

    fn event_line(&mut self, line: &[u8]) {
        let Some(data) = line.strip_prefix(b"data:") else {
            return;
        };
        if let Ok(v) = serde_json::from_slice::<Value>(data.trim_ascii()) {
            self.take(&v);
        }
    }

    fn take(&mut self, v: &Value) {
        let n = |x: &Value| x.as_i64().unwrap_or(0).max(0);
        match self.wire {
            Wire::Anthropic => {
                for u in [&v["usage"], &v["message"]["usage"]] {
                    if u.is_object() {
                        self.tokens.keep_max(Tokens {
                            input: n(&u["input_tokens"]),
                            output: n(&u["output_tokens"]),
                            cache_read: n(&u["cache_read_input_tokens"]),
                            cache_write: n(&u["cache_creation_input_tokens"]),
                        });
                    }
                }
            }
            Wire::Chat => {
                let u = &v["usage"];
                if u.is_object() {
                    let prompt = n(&u["prompt_tokens"]);
                    let cached = n(&u["prompt_tokens_details"]["cached_tokens"])
                        .max(n(&u["prompt_cache_hit_tokens"]))
                        .min(prompt);
                    self.tokens.keep_max(Tokens {
                        input: prompt - cached,
                        output: n(&u["completion_tokens"]),
                        cache_read: cached,
                        cache_write: 0,
                    });
                }
            }
            Wire::Responses => {
                for u in [&v["usage"], &v["response"]["usage"]] {
                    if u.is_object() {
                        let input = n(&u["input_tokens"]);
                        let cached = n(&u["input_tokens_details"]["cached_tokens"]).min(input);
                        self.tokens.keep_max(Tokens {
                            input: input - cached,
                            output: n(&u["output_tokens"]),
                            cache_read: cached,
                            cache_write: 0,
                        });
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(wire: Wire, events: &[&str]) -> Tokens {
        let mut s = Scanner::new(wire, true);
        let text: String = events
            .iter()
            .map(|e| format!("event: x\ndata: {e}\n\n"))
            .collect();
        // Split mid-line, as the network does.
        for chunk in text.as_bytes().chunks(7) {
            s.feed(chunk);
        }
        s.finish();
        s.tokens
    }

    #[test]
    fn anthropic_stream() {
        let t = stream(
            Wire::Anthropic,
            &[
                r#"{"type":"message_start","message":{"usage":{"input_tokens":12,"cache_read_input_tokens":4000,"cache_creation_input_tokens":300,"output_tokens":1}}}"#,
                r#"{"type":"content_block_delta","delta":{"text":"hi"}}"#,
                r#"{"type":"message_delta","usage":{"output_tokens":87}}"#,
                r#"{"type":"message_stop"}"#,
            ],
        );
        assert_eq!(
            t,
            Tokens {
                input: 12,
                output: 87,
                cache_read: 4000,
                cache_write: 300
            }
        );
    }

    #[test]
    fn anthropic_whole() {
        let mut s = Scanner::new(Wire::Anthropic, false);
        s.feed(br#"{"type":"message","content":[],"usage":{"input_tokens":5,"output_tokens":9}}"#);
        s.finish();
        assert_eq!(
            s.tokens,
            Tokens {
                input: 5,
                output: 9,
                ..Default::default()
            }
        );
        // count_tokens answers aren't usage.
        let mut s = Scanner::new(Wire::Anthropic, false);
        s.feed(br#"{"input_tokens":5000}"#);
        s.finish();
        assert!(!s.tokens.any());
    }

    #[test]
    fn chat_stream_with_cache() {
        let t = stream(
            Wire::Chat,
            &[
                r#"{"choices":[{"delta":{"content":"a"}}],"usage":null}"#,
                r#"{"choices":[],"usage":{"prompt_tokens":1000,"completion_tokens":50,"prompt_tokens_details":{"cached_tokens":800}}}"#,
                "[DONE]",
            ],
        );
        assert_eq!(
            t,
            Tokens {
                input: 200,
                output: 50,
                cache_read: 800,
                cache_write: 0
            }
        );
        let t = stream(
            Wire::Chat,
            &[
                r#"{"usage":{"prompt_tokens":100,"completion_tokens":5,"prompt_cache_hit_tokens":60}}"#,
            ],
        );
        assert_eq!(
            t,
            Tokens {
                input: 40,
                output: 5,
                cache_read: 60,
                cache_write: 0
            }
        );
    }

    #[test]
    fn responses_stream() {
        let t = stream(
            Wire::Responses,
            &[
                r#"{"type":"response.created","response":{"usage":null}}"#,
                r#"{"type":"response.completed","response":{"usage":{"input_tokens":300,"output_tokens":20,"input_tokens_details":{"cached_tokens":100}}}}"#,
            ],
        );
        assert_eq!(
            t,
            Tokens {
                input: 200,
                output: 20,
                cache_read: 100,
                cache_write: 0
            }
        );
    }

    #[test]
    fn junk_is_ignored() {
        let t = stream(
            Wire::Chat,
            &["not json", r#"{"usage":{"prompt_tokens":-5}}"#],
        );
        assert!(!t.any());
    }
}
