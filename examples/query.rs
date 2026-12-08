use hydra_adapter::{HydraClient, HydraConfig, UtxoFilter};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let node_url = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "http://127.0.0.1:4001".into());
    let client = HydraClient::new(HydraConfig { node_url })?;
    println!(
        "Head: {}",
        serde_json::to_string_pretty(&client.head().await?)?
    );
    println!(
        "UTxOs: {}",
        serde_json::to_string_pretty(&client.utxos(&UtxoFilter::default()).await?)?
    );
    println!(
        "Parameters: {}",
        serde_json::to_string_pretty(&client.protocol_parameters().await?)?
    );
    Ok(())
}
