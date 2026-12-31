use std::time::Duration;

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let address = std::env::args().nth(1).unwrap_or_else(|| "127.0.0.1:9099".to_owned());
    let listener = tokio::net::TcpListener::bind(&address).await?;
    println!("The pretend AI runs at http://{address}/v1 (any key works, for example \"test\")");
    axum::serve(listener, hubbub_mock_llm::router(Duration::from_millis(35))).await
}
