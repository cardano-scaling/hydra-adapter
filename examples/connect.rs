use hydra_adapter::{HydraConfig, HydraError, WebSocketClient};

#[tokio::main]
async fn main() -> Result<(), HydraError> {
    let config = HydraConfig {
        node_url: "http://13.37.150.125:4001".to_owned(),
    };

    let client = WebSocketClient::new(config)?;
    let mut connection = client.connect().await?;
    println!("Connected to Hydra; waiting for messages (Ctrl+C to stop).");

    while let Some(message) = connection.next_message().await? {
        println!("Received: {message:#?}");
    }

    println!("Connection closed");
    Ok(())
}
