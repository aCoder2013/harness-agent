use super::deepseek::{DeepSeek, SystemPrompt, UserPrompt};

/// 测试 DeepSeek 接口（需设置环境变量 DEEPSEEK_API_KEY，未设置则跳过）
#[tokio::test]
async fn test_send_request() {
    let Ok(api_key) = std::env::var("DEEPSEEK_API_KEY") else {
        eprintln!("skip test_send_request: DEEPSEEK_API_KEY not set");
        return;
    };

    let deepseek = DeepSeek::new(
        api_key,
        "https://api.deepseek.com/chat/completions".to_string(),
    )
    .expect("failed to build HTTP client");
    let response = deepseek
        .send_request(
            SystemPrompt::new("system", "你是一个助手"),
            UserPrompt::new("user", "你好"),
        )
        .await
        .expect("request failed");
    let status = response.status();
    let body = response.text().await.expect("failed to read body");
    println!("status: {}", status);
    println!("body: {}", body);
    assert_eq!(status.as_u16(), 200);
}
