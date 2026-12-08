use std::net::SocketAddr;

use anyhow::Context;
use clap::Args;
use veilgate_api::AppState;
use veilgate_config::settings::Settings;

#[derive(Args, Default)]
pub struct ServeArgs {
    #[arg(long, env = "HOST", default_value = "0.0.0.0")]
    pub host: Option<String>,
    #[arg(long, env = "PORT", default_value_t = 7126)]
    pub port: u16,
}

pub fn load_settings() -> anyhow::Result<Settings> {
    Settings::load().map_err(|e| anyhow::anyhow!("{e}"))
}

pub fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}

pub async fn run(args: ServeArgs) -> anyhow::Result<()> {
    init_tracing();
    let settings = load_settings()?;
    let state = AppState::new(settings)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    if let Err(message) = state.gateway().await {
        tracing::error!("The model configuration is invalid; requests will fail: {message}");
    }
    let host = args.host.unwrap_or_else(|| "0.0.0.0".into());
    let address: SocketAddr = format!("{host}:{}", args.port)
        .parse()
        .with_context(|| format!("invalid listen address {host}:{}", args.port))?;
    let listener = tokio::net::TcpListener::bind(address)
        .await
        .with_context(|| format!("cannot listen on {address}"))?;
    tracing::info!("Veilgate listening on http://{address}");
    axum_serve(listener, veilgate_api::app(state)).await
}

async fn axum_serve(listener: tokio::net::TcpListener, app: axum::Router) -> anyhow::Result<()> {
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown())
    .await?;
    Ok(())
}

async fn shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! { () = ctrl_c => {}, () = terminate => {} }
}
