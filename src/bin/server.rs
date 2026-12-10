use clap::Parser;
use hydra_adapter::{HeadId, HttpOptions, HydraClient, HydraConfig, server};
use std::{net::SocketAddr, time::Duration};

#[derive(Parser)]
#[command(
    version,
    about = "Query Hydra information and submit signed transactions over HTTP"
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
    #[arg(long, env = "HYDRA_A2A_URL", value_parser= parse_a2a_url)]
    a2a_url: Option<url::Url>,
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
    eprintln!("Hydra API listening on {}", listener.local_addr()?);
    let app = match args.a2a_url {
        Some(url) => server::router_with_a2a(client, url.as_str()),
        None => server::router(client),
    };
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
