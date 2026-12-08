use clap::Parser;
use hydra_adapter::{HeadId, HttpOptions, HydraClient, HydraConfig, server};
use std::{net::SocketAddr, time::Duration};

#[derive(Parser)]
#[command(
    version,
    about = "Query Hydra information over HTTP without a WebSocket cache"
)]
struct Args {
    #[arg(long, env = "HYDRA_NODE_URL")]
    node_url: String,
    #[arg(long, env = "HYDRA_LISTEN", default_value = "127.0.0.1:8080")]
    listen: SocketAddr,
    #[arg(long, env = "HYDRA_TIMEOUT_MS", default_value = "10000", value_parser = clap::value_parser!(u64).range(1..))]
    timeout_ms: u64,
    #[arg(long, env = "HYDRA_EXPECTED_HEAD_ID")]
    expected_head_id: Option<String>,
    #[arg(long, env = "HYDRA_MAX_RESPONSE_BYTES", default_value = "33554432")]
    max_response_bytes: usize,
}
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    let expected_head_id = args.expected_head_id.map(HeadId::try_from).transpose()?;
    let client = HydraClient::with_options(
        HydraConfig {
            node_url: args.node_url,
        },
        HttpOptions {
            timeout: Duration::from_millis(args.timeout_ms),
            expected_head_id,
            max_response_bytes: args.max_response_bytes,
        },
    )?;
    let listener = tokio::net::TcpListener::bind(args.listen).await?;
    eprintln!(
        "Hydra information API listening on {}",
        listener.local_addr()?
    );
    axum::serve(listener, server::router(client))
        .with_graceful_shutdown(shutdown())
        .await?;
    Ok(())
}
async fn shutdown() {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("install SIGTERM handler");
        tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = terminate.recv() => {} }
    }
    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c()
            .await
            .expect("install Ctrl-C handler");
    }
}
