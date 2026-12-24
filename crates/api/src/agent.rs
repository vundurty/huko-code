//! Adapters: each agent's own headless output, turned into one common event
//! stream that the chat shows (and the reply filter checks).

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Agent {
    Claude,
    Opencode,
}

impl Agent {
    pub const ALL: [Agent; 2] = [Agent::Claude, Agent::Opencode];

    pub fn name(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Opencode => "opencode",
        }
    }
    /// The agent's own name, as its makers write it.
    pub fn label(self) -> &'static str {
        match self {
            Agent::Claude => "Claude Code",
            Agent::Opencode => "opencode",
        }
    }
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "claude" => Some(Agent::Claude),
            "opencode" => Some(Agent::Opencode),
            _ => None,
        }
    }
    /// The shell script that runs one turn in the sandbox. Everything it
    /// needs comes in as environment variables (MSG, MODEL, RULE, SID), so
    /// nothing a member types is ever pasted into the script itself.
    pub fn script(self) -> &'static str {
        match self {
            Agent::Claude => {
                r#"cd "$PROJECT" || exit 1
set -- -p "$MSG" --model "$MODEL" --dangerously-skip-permissions --output-format stream-json --verbose
[ -n "$RULE" ] && set -- "$@" --append-system-prompt "$RULE"
[ -n "$SID" ] && set -- "$@" --resume "$SID"
exec timeout 600 env ANTHROPIC_DEFAULT_HAIKU_MODEL="$MODEL" claude "$@""#
            }
            Agent::Opencode => {
                r#"cd "$PROJECT" || exit 1
mkdir -p ~/.config/opencode
printf %s "$RULE" > ~/.config/opencode/chat-only.md
printf %s "$CONFIG" > ~/.config/opencode/opencode.json
set -- run --format json --auto -m "proxy/$MODEL"
[ -n "$SID" ] && set -- "$@" --session "$SID"
exec timeout 600 opencode "$@" "$MSG""#
            }
        }
    }
}

/// opencode's settings: the proxy as its only provider, and for chat-only
/// members the rule as an instructions file outside the project, where the
/// agent can't edit it.
pub fn opencode_config(model: &str, chat_only: bool) -> String {
    let mut config = serde_json::json!({
        "$schema": "https://opencode.ai/config.json",
        "autoupdate": false,
        "share": "disabled",
        "provider": {
            "proxy": {
                "npm": "@ai-sdk/openai-compatible",
                "name": "Code model proxy",
                "options": { "baseURL": "http://model-proxy:8080/v1", "apiKey": "{env:OPENAI_API_KEY}" },
                "models": { model: { "name": model } }
            }
        }
    });
    if chat_only {
        config["instructions"] = serde_json::json!(["/home/node/.config/opencode/chat-only.md"]);
    }
    config.to_string()
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Something the agent says to the member.
    Text(String),
    /// A step it took: a file edited, a command run.
    Step(String),
    /// The agent's own session id, to continue the conversation next turn.
    Session(String),
    /// Tokens used: fresh input, cached input, output.
    Usage {
        input: u64,
        cached: u64,
        output: u64,
    },
}

/// Turns one line of an agent's output into events.
pub fn events(agent: Agent, line: &str, project: &str) -> Vec<Event> {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return vec![];
    };
    match agent {
        Agent::Claude => claude(&v, project),
        Agent::Opencode => opencode(&v, project),
    }
}

fn claude(v: &Value, project: &str) -> Vec<Event> {
    let mut out = Vec::new();
    match v["type"].as_str() {
        Some("system") if v["subtype"] == "init" => {
            if let Some(s) = v["session_id"].as_str() {
                out.push(Event::Session(s.to_string()));
            }
        }
        Some("assistant") => {
            for b in v["message"]["content"].as_array().into_iter().flatten() {
                match b["type"].as_str() {
                    Some("text") => {
                        let t = b["text"].as_str().unwrap_or("").trim();
                        if !t.is_empty() {
                            out.push(Event::Text(t.to_string()));
                        }
                    }
                    Some("tool_use") => {
                        let name = b["name"].as_str().unwrap_or("");
                        out.push(Event::Step(step(name, &b["input"], project)));
                    }
                    _ => {}
                }
            }
        }
        Some("result") => {
            let u = &v["usage"];
            out.push(Event::Usage {
                input: u["input_tokens"].as_u64().unwrap_or(0),
                cached: u["cache_read_input_tokens"].as_u64().unwrap_or(0),
                output: u["output_tokens"].as_u64().unwrap_or(0),
            });
        }
        _ => {}
    }
    out
}

fn opencode(v: &Value, project: &str) -> Vec<Event> {
    let mut out = Vec::new();
    if let Some(s) = v["sessionID"].as_str() {
        out.push(Event::Session(s.to_string()));
    }
    let p = &v["part"];
    match v["type"].as_str() {
        Some("text") => {
            let t = p["text"].as_str().unwrap_or("").trim();
            if !t.is_empty() {
                out.push(Event::Text(t.to_string()));
            }
        }
        Some("tool_use") => {
            let tool = p["tool"].as_str().unwrap_or("");
            let mut input = p["state"]["input"].clone();
            if input.get("command").is_none() && input.get("filePath").is_none() {
                input = serde_json::json!({ "title": p["state"]["title"] });
            }
            out.push(Event::Step(step(tool, &input, project)));
        }
        Some("step_finish") => {
            let t = &p["tokens"];
            out.push(Event::Usage {
                input: t["input"].as_u64().unwrap_or(0),
                cached: t["cache"]["read"].as_u64().unwrap_or(0),
                output: t["output"].as_u64().unwrap_or(0),
            });
        }
        _ => {}
    }
    out
}

/// A one-line description of a tool call, the same for every agent.
fn step(tool: &str, input: &Value, project: &str) -> String {
    let path = ["file_path", "filePath", "path", "title"]
        .iter()
        .find_map(|k| input[*k].as_str())
        .map(|p| {
            p.strip_prefix(project)
                .unwrap_or(p)
                .trim_start_matches('/')
                .to_string()
        })
        .unwrap_or_default();
    let command = input["command"].as_str().unwrap_or("");
    let short = |s: &str| {
        let s = s.lines().next().unwrap_or("");
        if s.chars().count() > 90 {
            format!("{}…", s.chars().take(90).collect::<String>())
        } else {
            s.to_string()
        }
    };
    match tool.to_lowercase().as_str() {
        "write" | "edit" | "multiedit" | "patch" | "notebookedit" => format!("Edited {path}"),
        "bash" => format!("Ran `{}`", short(command)),
        "read" => format!("Read {path}"),
        "glob" | "grep" | "ls" | "list" => "Searched the project".to_string(),
        "todowrite" | "todoread" => "Updated its plan".to_string(),
        other => format!("Used {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: &str = "/workspace/project";

    #[test]
    fn claude_stream_becomes_events() {
        let lines = [
            r#"{"type":"system","subtype":"init","session_id":"abc"}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"On it."},{"type":"tool_use","name":"Write","input":{"file_path":"/workspace/project/src/main.js","content":"x"}}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash","input":{"command":"npm run build"}}]}}"#,
            r#"{"type":"result","result":"Done.","usage":{"input_tokens":10,"cache_read_input_tokens":20,"output_tokens":3}}"#,
            "not json",
        ];
        let got: Vec<_> = lines
            .iter()
            .flat_map(|l| events(Agent::Claude, l, P))
            .collect();
        assert_eq!(
            got,
            [
                Event::Session("abc".into()),
                Event::Text("On it.".into()),
                Event::Step("Edited src/main.js".into()),
                Event::Step("Ran `npm run build`".into()),
                Event::Usage {
                    input: 10,
                    cached: 20,
                    output: 3
                },
            ]
        );
    }

    #[test]
    fn opencode_stream_becomes_events() {
        let lines = [
            r#"{"type":"tool_use","sessionID":"s1","part":{"tool":"write","state":{"input":{"filePath":"/workspace/project/index.html","content":"x"},"title":"index.html"}}}"#,
            r#"{"type":"tool_use","sessionID":"s1","part":{"tool":"bash","state":{"input":{"command":"node --test"},"title":"node --test"}}}"#,
            r#"{"type":"text","sessionID":"s1","part":{"text":"All tests pass."}}"#,
            r#"{"type":"step_finish","sessionID":"s1","part":{"tokens":{"input":5,"output":2,"cache":{"read":7}}}}"#,
        ];
        let got: Vec<_> = lines
            .iter()
            .flat_map(|l| events(Agent::Opencode, l, P))
            .filter(|e| !matches!(e, Event::Session(_)))
            .collect();
        assert_eq!(
            got,
            [
                Event::Step("Edited index.html".into()),
                Event::Step("Ran `node --test`".into()),
                Event::Text("All tests pass.".into()),
                Event::Usage {
                    input: 5,
                    cached: 7,
                    output: 2
                },
            ]
        );
    }

    #[test]
    fn chat_only_opencode_config_carries_the_rule_file() {
        let v: Value =
            serde_json::from_str(&opencode_config("deepseek/deepseek-flash", true)).unwrap();
        assert_eq!(
            v["instructions"][0],
            "/home/node/.config/opencode/chat-only.md"
        );
        let v: Value =
            serde_json::from_str(&opencode_config("deepseek/deepseek-flash", false)).unwrap();
        assert!(v.get("instructions").is_none());
    }
}
