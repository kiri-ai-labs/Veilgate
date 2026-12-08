use veilgate_tools::demo_server::app;

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let mut host = "127.0.0.1".to_string();
    let mut port = 8765u16;
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--host" => host = args.next().unwrap_or(host),
            "--port" => port = args.next().and_then(|p| p.parse().ok()).unwrap_or(port),
            _ => {}
        }
    }
    let listener = tokio::net::TcpListener::bind((host.as_str(), port)).await?;
    println!("MCP demo server at http://{host}:{port}/mcp");
    axum::serve(listener, app()).await
}
