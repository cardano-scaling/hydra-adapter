use clap::Parser;
use hydra_adapter::{HeadId, HttpOptions, HydraClient, HydraConfig, TradeStore, server};
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Parser)]
#[command(version, about = "Serve the Hydra agent workflow over A2A HTTP")]
struct Args {
    /// Trusted JSON manifest for one transaction. Never put signing keys in this file.
    #[arg(long)]
    signing_request: Option<std::path::PathBuf>,
    #[arg(long, default_value = "900", value_parser = clap::value_parser!(u64).range(1..=86400))]
    signing_ttl_secs: u64,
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
    #[arg(long, env = "HYDRA_A2A_URL", value_parser= parse_a2a_url)]
    a2a_url: url::Url,
    #[arg(long, env = "HYDRA_NETWORK", value_enum, default_value = "preview")]
    network: hydra_adapter::signing::SigningNetwork,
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
    let signing = args
        .signing_request
        .map(|path| {
            use std::io::Read;
            let mut bytes = Vec::new();
            std::fs::File::open(path)?
                .take(1024 * 1024 + 8193)
                .read_to_end(&mut bytes)?;
            if bytes.len() > 1024 * 1024 + 8192 {
                return Err("signing manifest too large".into());
            }
            let request = serde_json::from_slice(&bytes)?;
            hydra_adapter::signing::SigningSession::new(
                request,
                args.a2a_url.as_str(),
                Duration::from_secs(args.signing_ttl_secs),
            )
            .map_err(|error| -> Box<dyn std::error::Error> { error.into() })
        })
        .transpose()?;
    let listener = tokio::net::TcpListener::bind(args.listen).await?;
    eprintln!("Hydra A2A listening on {}", listener.local_addr()?);
    let trade_store = Arc::new(Mutex::new(TradeStore::default()));
    let app = server::router_with_signing(
        client,
        args.a2a_url.as_str(),
        signing,
        trade_store,
        args.network,
    )?;
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown())
        .await?;
    Ok(())
}

fn parse_a2a_url(value: &str) -> Result<url::Url, String> {
    let url = url::Url::parse(value).map_err(|e| e.to_string())?;

    if !["http", "https"].contains(&url.scheme()) {
        return Err("URL scheme must be HTTP/S".to_owned());
    }

    if url.password().is_some() || !url.username().is_empty() {
        return Err("A2A URL must not contain credentials".to_owned());
    }

    if url.query().is_some() || url.fragment().is_some() || url.path() != "/" {
        return Err("A2A URL must point to the server root without a query or fragment".to_owned());
    }

    Ok(url)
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
