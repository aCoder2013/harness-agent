/// Agent 执行过程中的可展示事件
#[derive(Debug, Clone)]
pub enum AgentEvent {
    Round(usize),
    /// 流式增量：思考链片段（[思考模式](https://api-docs.deepseek.com/zh-cn/guides/thinking_mode)）
    ReasoningDelta(String),
    /// 流式增量：回答/决策文字片段
    ContentDelta(String),
    ToolInvoke {
        name: String,
        arguments: String,
    },
    ToolOutput {
        name: String,
        output: String,
    },
    /// 当前上下文 token 数（API usage 更新后）
    TokensUpdated(u32),
    FinalResponse(String),
}
