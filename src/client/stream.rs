use serde::Deserialize;

use super::deepseek::{AssistantMessage, ToolCall, TokenUsage};

#[derive(Debug, Default)]
pub struct AssistantStreamBuilder {
    role: String,
    content: String,
    reasoning_content: String,
    tool_calls: Vec<ToolCallSlot>,
}

#[derive(Debug, Default)]
struct ToolCallSlot {
    id: String,
    call_type: String,
    name: String,
    arguments: String,
}

impl AssistantStreamBuilder {
    pub fn apply_chunk(&mut self, chunk: &StreamChunk) {
        if let Some(choice) = chunk.choices.first() {
            let delta = &choice.delta;
            if let Some(role) = &delta.role {
                self.role = role.clone();
            }
            if let Some(text) = &delta.reasoning_content {
                self.reasoning_content.push_str(text);
            }
            if let Some(text) = &delta.content {
                self.content.push_str(text);
            }
            if let Some(calls) = &delta.tool_calls {
                for call in calls {
                    self.merge_tool_call(call);
                }
            }
        }
    }

    pub fn into_message(self) -> AssistantMessage {
        let tool_calls = if self.tool_calls.is_empty() {
            None
        } else {
            Some(
                self.tool_calls
                    .into_iter()
                    .map(|slot| ToolCall {
                        id: slot.id,
                        call_type: if slot.call_type.is_empty() {
                            "function".into()
                        } else {
                            slot.call_type
                        },
                        function: super::deepseek::FunctionCall {
                            name: slot.name,
                            arguments: slot.arguments,
                        },
                    })
                    .collect(),
            )
        };

        AssistantMessage {
            role: if self.role.is_empty() {
                "assistant".into()
            } else {
                self.role
            },
            content: if self.content.is_empty() {
                None
            } else {
                Some(self.content)
            },
            reasoning_content: if self.reasoning_content.is_empty() {
                None
            } else {
                Some(self.reasoning_content)
            },
            tool_calls,
        }
    }

    fn merge_tool_call(&mut self, call: &StreamToolCallDelta) {
        while self.tool_calls.len() <= call.index {
            self.tool_calls.push(ToolCallSlot::default());
        }
        let slot = &mut self.tool_calls[call.index];
        if let Some(id) = &call.id {
            slot.id.clone_from(id);
        }
        if let Some(t) = &call.call_type {
            slot.call_type.clone_from(t);
        }
        if let Some(function) = &call.function {
            if let Some(name) = &function.name {
                slot.name.push_str(name);
            }
            if let Some(args) = &function.arguments {
                slot.arguments.push_str(args);
            }
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct StreamChunk {
    #[serde(default)]
    pub choices: Vec<StreamChoice>,
    pub usage: Option<TokenUsage>,
}

#[derive(Debug, Deserialize)]
pub struct StreamChoice {
    pub delta: StreamDelta,
}

#[derive(Debug, Default, Deserialize)]
pub struct StreamDelta {
    pub role: Option<String>,
    pub content: Option<String>,
    pub reasoning_content: Option<String>,
    pub tool_calls: Option<Vec<StreamToolCallDelta>>,
}

#[derive(Debug, Deserialize)]
pub struct StreamToolCallDelta {
    pub index: usize,
    pub id: Option<String>,
    #[serde(rename = "type")]
    pub call_type: Option<String>,
    pub function: Option<StreamFunctionDelta>,
}

#[derive(Debug, Deserialize)]
pub struct StreamFunctionDelta {
    pub name: Option<String>,
    pub arguments: Option<String>,
}

/// 解析 SSE `data:` 行；`[DONE]` 返回 None
pub fn parse_sse_data(line: &str) -> Option<Result<StreamChunk, String>> {
    let line = line.trim();
    if line.is_empty() || line.starts_with(':') {
        return None;
    }
    let payload = line.strip_prefix("data:")?.trim();
    if payload == "[DONE]" {
        return None;
    }
    Some(
        serde_json::from_str(payload)
            .map_err(|e| format!("invalid stream JSON: {e}; payload: {payload}")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_tool_call_deltas_by_index() {
        let mut builder = AssistantStreamBuilder::default();
        let chunk: StreamChunk = serde_json::from_str(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"read","arguments":"{\"path\""}}]}}]}"#,
        )
        .unwrap();
        builder.apply_chunk(&chunk);

        let chunk2: StreamChunk = serde_json::from_str(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":":\"a.txt\"}"}}]}}]}"#,
        )
        .unwrap();
        builder.apply_chunk(&chunk2);

        let msg = builder.into_message();
        let calls = msg.tool_calls.expect("tool calls");
        assert_eq!(calls[0].function.name, "read");
        assert_eq!(calls[0].function.arguments, r#"{"path":"a.txt"}"#);
    }

    #[test]
    fn parses_reasoning_delta() {
        let mut builder = AssistantStreamBuilder::default();
        let chunk: StreamChunk = serde_json::from_str(
            r#"{"choices":[{"delta":{"reasoning_content":"think"}}]}"#,
        )
        .unwrap();
        builder.apply_chunk(&chunk);
        assert_eq!(
            builder.into_message().reasoning_content.as_deref(),
            Some("think")
        );
    }

    #[test]
    fn ignores_done_marker() {
        assert!(parse_sse_data("data: [DONE]").is_none());
    }
}
