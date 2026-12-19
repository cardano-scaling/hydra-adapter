//! Loopback-only server for the browser tests with one fixed synthetic transaction.
use hydra_adapter::{
    HydraClient, HydraConfig, server,
    signing::{PreparedSigningRequest, SigningNetwork, SigningSession, SigningTarget},
};
use std::time::Duration;
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mock_port: u16 = std::env::args()
        .nth(1)
        .ok_or("missing mock node port")?
        .parse()?;
    let client = HydraClient::new(HydraConfig {
        node_url: format!("http://127.0.0.1:{mock_port}"),
    })?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}", listener.local_addr()?);
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../tests/fixtures/signing.json"))?;
    let request = PreparedSigningRequest {
        cbor_hex: serde_json::from_value(fixture["cborHex"].clone())?,
        expected_signers: vec![serde_json::from_value(fixture["signerHashes"][0].clone())?],
        target: SigningTarget::L1,
        network: SigningNetwork::Preview,
    };
    let session = SigningSession::new(request, &url, Duration::from_secs(60))?;
    let router = server::router_with_signing(
        client,
        &url,
        Some(session),
        Default::default(),
        SigningNetwork::Preview,
    )?;
    println!("{url}");
    axum::serve(listener, router).await?;
    Ok(())
}
