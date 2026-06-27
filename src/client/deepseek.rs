use std::error::Error as StdError;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::Error;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::events::AgentEvent;
use super::stream::{AssistantStreamBuilder, StreamChunk, parse_sse_data};
use super::tool::{ToolError, ToolRegistry};

use crate::session_log::SessionLogger;
use crate::session_stats::{ReasoningEffort, SessionStats};

/// 接入 deepseek 接口
pub struct DeepSeek {
    api_key: String,
    base_url: String,
    model: String,
    client: reqwest::Client,
}

/// [列出模型](https://api-docs.deepseek.com/zh-cn/api/list-models) 返回的模型信息
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ModelInfo {
    pub id: String,
    pub object: String,
    pub owned_by: String,
}

#[derive(Debug, Deserialize)]
struct ModelsListResponse {
    data: Vec<ModelInfo>,
}

pub const DEFAULT_MODEL: &str = "deepseek-chat";

/// 系统提示词
#[cfg(test)]
pub struct SystemPrompt {
    pub role: String,
    pub content: String,
}

#[cfg(test)]
impl SystemPrompt {
    pub fn new(role: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            content: content.into(),
        }
    }
}

/// 用户提示词
#[cfg(test)]
pub struct UserPrompt {
    pub role: String,
    pub content: String,
}

#[cfg(test)]
impl UserPrompt {
    pub fn new(role: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            content: content.into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".into(),
            content: Some(content.into()),
            reasoning_content: None,
            tool_calls: None,
            tool_call_id: None,
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".into(),
            content: Some(content.into()),
            reasoning_content: None,
            tool_calls: None,
            tool_call_id: None,
        }
    }

    pub fn tool(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: "tool".into(),
            content: Some(content.into()),
            reasoning_content: None,
            tool_calls: None,
            tool_call_id: Some(tool_call_id.into()),
        }
    }

    pub fn from_assistant(message: AssistantMessage) -> Self {
        Self {
            role: message.role,
            content: message.content,
            reasoning_content: message.reasoning_content,
            tool_calls: message.tool_calls,
            tool_call_id: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    #[serde(rename = "type")]
    pub call_type: String,
    pub function: FunctionCall,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FunctionCall {
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct TokenUsage {
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    pub total_tokens: u32,
    #[serde(default)]
    pub prompt_cache_hit_tokens: u32,
    #[serde(default)]
    pub prompt_cache_miss_tokens: u32,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AssistantMessage {
    pub role: String,
    pub content: Option<String>,
    pub reasoning_content: Option<String>,
    pub tool_calls: Option<Vec<ToolCall>>,
}

pub struct ChatToolOptions<'a> {
    pub thinking: bool,
    pub reasoning_effort: ReasoningEffort,
    pub session_log: Option<&'a SessionLogger>,
    pub stats: &'a mut SessionStats,
    pub cancel: &'a AtomicBool,
    pub on_event: Option<&'a dyn Fn(AgentEvent)>,
}

enum LoopSubmit {
    Completion,
    ToolCall(ToolCall),
}

enum LoopReceive {
    Assistant {
        message: AssistantMessage,
        usage: Option<TokenUsage>,
    },
    ToolResult {
        call: ToolCall,
        output: String,
    },
}

struct AgentLoop<'a> {
    client: &'a DeepSeek,
    tools: &'a ToolRegistry,
    messages: &'a mut Vec<ChatMessage>,
    thinking: bool,
    reasoning_effort: ReasoningEffort,
    cancel: &'a AtomicBool,
    on_event: Option<&'a dyn Fn(AgentEvent)>,
    submit_rx: mpsc::Receiver<LoopSubmit>,
    receive_tx: mpsc::Sender<LoopReceive>,
}

impl AgentLoop<'_> {
    async fn run_once(&mut self) -> Result<(), ChatError> {
        let Some(submit) = self.submit_rx.recv().await else {
            return Err(ChatError::Api("agent submit queue closed".into()));
        };

        match submit {
            LoopSubmit::Completion => {
                let (message, usage) = self
                    .client
                    .chat_completion(
                        self.messages,
                        Some(self.tools),
                        self.thinking,
                        self.reasoning_effort,
                        self.cancel,
                        self.on_event,
                    )
                    .await?;
                self.receive_tx
                    .send(LoopReceive::Assistant { message, usage })
                    .await
                    .map_err(|_| ChatError::Api("agent receive queue closed".into()))?;
            }
            LoopSubmit::ToolCall(call) => {
                let output = match self
                    .tools
                    .execute(&call.function.name, &call.function.arguments)
                {
                    Ok(output) if output.is_error => {
                        format!("TOOL ERROR: {}", output.content)
                    }
                    Ok(output) => output.content,
                    Err(e) => {
                        format!(
                            "TOOL ERROR: {e}\nFix the arguments and call `{name}` again.",
                            name = call.function.name
                        )
                    }
                };
                self.receive_tx
                    .send(LoopReceive::ToolResult { call, output })
                    .await
                    .map_err(|_| ChatError::Api("agent receive queue closed".into()))?;
            }
        }

        Ok(())
    }
}

#[derive(Debug)]
pub enum ChatError {
    Http(Error),
    Tool(ToolError),
    Api(String),
    Interrupted,
}

impl std::fmt::Display for ChatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Http(e) => {
                write!(f, "http error: {e}")?;
                if let Some(source) = e.source() {
                    write!(f, " ({source})")?;
                }
                Ok(())
            }
            Self::Tool(e) => write!(f, "{e}"),
            Self::Api(msg) => write!(f, "api error: {msg}"),
            Self::Interrupted => write!(f, "interrupted"),
        }
    }
}

impl std::error::Error for ChatError {}

impl From<Error> for ChatError {
    fn from(value: Error) -> Self {
        Self::Http(value)
    }
}

impl From<ToolError> for ChatError {
    fn from(value: ToolError) -> Self {
        Self::Tool(value)
    }
}

impl DeepSeek {
    /// 使用 reqwest 接入；自动读取 HTTPS_PROXY / HTTP_PROXY 环境变量
    pub fn new(api_key: String, base_url: String) -> Result<Self, Error> {
        Self::with_model(api_key, base_url, DEFAULT_MODEL)
    }

    pub fn with_model(
        api_key: String,
        base_url: String,
        model: impl Into<String>,
    ) -> Result<Self, Error> {
        Ok(Self {
            api_key,
            base_url,
            model: model.into(),
            client: build_http_client()?,
        })
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn set_model(&mut self, model: impl Into<String>) {
        self.model = model.into();
    }

    /// GET /models — 列出可用模型
    pub async fn list_models(&self) -> Result<Vec<ModelInfo>, ChatError> {
        let url = models_url(&self.base_url);
        let response = self
            .client
            .get(&url)
            .header("Authorization", format!("Bearer {}", self.api_key))
            .send()
            .await?;
        let status = response.status();
        let body = response.text().await?;
        if !status.is_success() {
            return Err(ChatError::Api(format!(
                "list models failed: status {status}: {body}"
            )));
        }
        let parsed: ModelsListResponse = serde_json::from_str(&body)
            .map_err(|e| ChatError::Api(format!("invalid models JSON: {e}; body: {body}")))?;
        Ok(parsed.data)
    }

    #[cfg(test)]
    pub async fn send_request(
        &self,
        system_prompt: SystemPrompt,
        user_prompt: UserPrompt,
    ) -> Result<reqwest::Response, Error> {
        let messages = json!([
            { "role": system_prompt.role, "content": system_prompt.content },
            { "role": user_prompt.role, "content": user_prompt.content },
        ]);
        self.post_chat(build_chat_body(
            &self.model,
            messages,
            None,
            false,
            ReasoningEffort::High,
            false,
        ))
        .await
    }

    /// 流式对话补全（SSE），支持思考模式 reasoning_content 增量输出
    pub async fn chat_completion(
        &self,
        messages: &[ChatMessage],
        tools: Option<&ToolRegistry>,
        thinking: bool,
        reasoning_effort: ReasoningEffort,
        cancel: &AtomicBool,
        on_event: Option<&dyn Fn(AgentEvent)>,
    ) -> Result<(AssistantMessage, Option<TokenUsage>), ChatError> {
        let message_values =
            serde_json::to_value(messages).map_err(|e| ChatError::Api(e.to_string()))?;
        let tool_defs = tools.map(|registry| registry.definitions());
        self.chat_completion_stream(
            message_values,
            tool_defs.as_deref(),
            thinking,
            reasoning_effort,
            cancel,
            on_event,
        )
        .await
    }

    async fn chat_completion_stream(
        &self,
        messages: Value,
        tools: Option<&[Value]>,
        thinking: bool,
        reasoning_effort: ReasoningEffort,
        cancel: &AtomicBool,
        on_event: Option<&dyn Fn(AgentEvent)>,
    ) -> Result<(AssistantMessage, Option<TokenUsage>), ChatError> {
        let body = build_chat_body(
            &self.model,
            messages,
            tools,
            thinking,
            reasoning_effort,
            true,
        );
        let response = self.post_chat(body).await?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await?;
            return Err(ChatError::Api(format!("status {status}: {body}")));
        }

        let mut builder = AssistantStreamBuilder::default();
        let mut usage = None;
        let mut buffer = String::new();
        let mut stream = response.bytes_stream();

        while let Some(chunk) = stream.next().await {
            if cancel.load(Ordering::Relaxed) {
                return Err(ChatError::Interrupted);
            }
            let bytes = chunk?;
            buffer.push_str(&String::from_utf8_lossy(&bytes));

            while let Some(pos) = buffer.find('\n') {
                let line = buffer[..=pos].to_string();
                buffer.drain(..=pos);
                if let Some(parsed) = parse_sse_data(&line) {
                    let chunk: StreamChunk = parsed.map_err(ChatError::Api)?;
                    emit_stream_deltas(&chunk, on_event);
                    if let Some(u) = chunk.usage.clone() {
                        usage = Some(u);
                    }
                    builder.apply_chunk(&chunk);
                }
            }
        }

        if buffer.trim().is_empty() {
            // trailing line without newline
        } else if let Some(parsed) = parse_sse_data(buffer.trim()) {
            let chunk: StreamChunk = parsed.map_err(ChatError::Api)?;
            emit_stream_deltas(&chunk, on_event);
            if let Some(u) = chunk.usage.clone() {
                usage = Some(u);
            }
            builder.apply_chunk(&chunk);
        }

        Ok((builder.into_message(), usage))
    }

    /// 多轮 tool call 循环，直到模型返回自然语言；由外部 cancel 触发中断
    pub async fn chat_with_tools(
        &self,
        messages: &mut Vec<ChatMessage>,
        tools: &ToolRegistry,
        options: ChatToolOptions<'_>,
    ) -> Result<String, ChatError> {
        let ChatToolOptions {
            thinking,
            reasoning_effort,
            session_log,
            stats,
            cancel,
            on_event,
        } = options;
        let emit = |event: AgentEvent| {
            if let Some(handler) = on_event {
                handler(event);
            }
        };
        let (submit_tx, submit_rx) = mpsc::channel(16);
        let (receive_tx, mut receive_rx) = mpsc::channel(16);
        let mut agent_loop = AgentLoop {
            client: self,
            tools,
            messages,
            thinking,
            reasoning_effort,
            cancel,
            on_event,
            submit_rx,
            receive_tx,
        };

        let mut round = 0usize;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(ChatError::Interrupted);
            }

            round += 1;
            if round > tools.max_rounds() {
                return Err(ChatError::Api(format!(
                    "tool loop exceeded max rounds ({})",
                    tools.max_rounds()
                )));
            }
            emit(AgentEvent::Round(round));

            submit_tx
                .send(LoopSubmit::Completion)
                .await
                .map_err(|_| ChatError::Api("agent submit queue closed".into()))?;
            agent_loop.run_once().await?;
            let Some(LoopReceive::Assistant {
                message: assistant,
                usage,
            }) = receive_rx.recv().await
            else {
                return Err(ChatError::Api("agent receive queue closed".into()));
            };

            if let Some(ref usage) = usage {
                stats.record_usage(usage);
                emit(AgentEvent::TokensUpdated(usage.prompt_tokens));
            }

            if let Some(ref reasoning) = assistant.reasoning_content
                && !reasoning.trim().is_empty()
                && let Some(log) = session_log
            {
                let _ = log.reasoning(reasoning);
            }

            if let Some(log) = session_log {
                let _ = log.llm_output(
                    assistant.content.as_deref(),
                    assistant.tool_calls.as_deref(),
                );
            }

            if let Some(tool_calls) = assistant.tool_calls.clone() {
                agent_loop
                    .messages
                    .push(ChatMessage::from_assistant(assistant));
                for tool_call in tool_calls {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(ChatError::Interrupted);
                    }

                    stats.record_tool_call();
                    emit(AgentEvent::ToolInvoke {
                        name: tool_call.function.name.clone(),
                        arguments: tool_call.function.arguments.clone(),
                    });

                    if let Some(log) = session_log {
                        let _ = log.tool_input(
                            &tool_call.function.name,
                            &tool_call.id,
                            &tool_call.function.arguments,
                        );
                    }

                    submit_tx
                        .send(LoopSubmit::ToolCall(tool_call))
                        .await
                        .map_err(|_| ChatError::Api("agent submit queue closed".into()))?;
                    agent_loop.run_once().await?;
                    let Some(LoopReceive::ToolResult { call, output }) = receive_rx.recv().await
                    else {
                        return Err(ChatError::Api("agent receive queue closed".into()));
                    };
                    if let Some(log) = session_log {
                        let _ = log.tool_output(&call.function.name, &call.id, &output);
                    }
                    emit(AgentEvent::ToolOutput {
                        name: call.function.name.clone(),
                        output: output.clone(),
                    });
                    agent_loop.messages.push(ChatMessage::tool(call.id, output));
                }
                continue;
            }

            let content = assistant.content.clone().unwrap_or_default();
            agent_loop
                .messages
                .push(ChatMessage::from_assistant(assistant));
            emit(AgentEvent::FinalResponse(content.clone()));
            return Ok(content);
        }
    }

    async fn post_chat(&self, body: Value) -> Result<reqwest::Response, Error> {
        match self
            .client
            .post(&self.base_url)
            .header("Authorization", format!("Bearer {}", self.api_key))
            .header("Content-Type", "application/json")
            .header("Accept", "text/event-stream")
            .json(&body)
            .send()
            .await
        {
            Ok(response) => Ok(response),
            Err(e) => self.retry_post(&body, e).await,
        }
    }

    async fn retry_post(&self, body: &Value, first_err: Error) -> Result<reqwest::Response, Error> {
        if !(first_err.is_connect() || first_err.is_timeout()) {
            return Err(first_err);
        }

        const MAX_ATTEMPTS: u32 = 3;
        for attempt in 2..=MAX_ATTEMPTS {
            tokio::time::sleep(Duration::from_millis(500 * attempt as u64)).await;
            match self
                .client
                .post(&self.base_url)
                .header("Authorization", format!("Bearer {}", self.api_key))
                .header("Content-Type", "application/json")
                .json(body)
                .send()
                .await
            {
                Ok(response) => return Ok(response),
                Err(e) if attempt < MAX_ATTEMPTS && (e.is_connect() || e.is_timeout()) => continue,
                Err(e) => return Err(e),
            }
        }
        Err(first_err)
    }
}

fn build_chat_body(
    model: &str,
    messages: Value,
    tools: Option<&[Value]>,
    thinking: bool,
    reasoning_effort: ReasoningEffort,
    stream: bool,
) -> Value {
    let mut body = json!({
        "model": model,
        "messages": messages,
    });

    if thinking {
        body["thinking"] = json!({"type": "enabled"});
        body["reasoning_effort"] = json!(reasoning_effort.api_value());
    } else {
        body["thinking"] = json!({"type": "disabled"});
    }

    if stream {
        body["stream"] = json!(true);
        body["stream_options"] = json!({"include_usage": true});
    }

    if let Some(tool_defs) = tools
        && !tool_defs.is_empty()
    {
        body["tools"] = json!(tool_defs);
    }

    body
}

fn emit_stream_deltas(chunk: &StreamChunk, on_event: Option<&dyn Fn(AgentEvent)>) {
    let Some(handler) = on_event else {
        return;
    };
    let Some(choice) = chunk.choices.first() else {
        return;
    };
    let delta = &choice.delta;
    if let Some(text) = &delta.reasoning_content
        && !text.is_empty()
    {
        handler(AgentEvent::ReasoningDelta(text.clone()));
    }
    if let Some(text) = &delta.content
        && !text.is_empty()
    {
        handler(AgentEvent::ContentDelta(text.clone()));
    }
}

fn build_http_client() -> Result<reqwest::Client, Error> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(180))
        .tcp_nodelay(true);

    if let Some(proxy_url) = proxy_from_env() {
        let mut proxy = reqwest::Proxy::all(&proxy_url)?;
        if let Some(no_proxy) = reqwest::NoProxy::from_env() {
            proxy = proxy.no_proxy(Some(no_proxy));
        }
        builder = builder.proxy(proxy);
    }

    builder.build()
}

fn proxy_from_env() -> Option<String> {
    [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ]
    .into_iter()
    .find_map(|key| std::env::var(key).ok())
}

fn models_url(chat_completions_url: &str) -> String {
    if let Some(base) = chat_completions_url.strip_suffix("/chat/completions") {
        format!("{base}/models")
    } else {
        format!("{}/models", chat_completions_url.trim_end_matches('/'))
    }
}

#[cfg(test)]
mod models_url_tests {
    use super::models_url;

    #[test]
    fn derives_models_endpoint() {
        assert_eq!(
            models_url("https://api.deepseek.com/chat/completions"),
            "https://api.deepseek.com/models"
        );
    }
}
