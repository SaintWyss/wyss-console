//! A phone without a phone, for the window tests: `phone KEYFILE pair CODE NAME` or
//! `phone KEYFILE call ID OP PARAMS`. Prints the answer.
use iroh::{Endpoint, SecretKey, endpoint::presets};
use wyss_remote::{client::Client, decode_code};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let key = match std::fs::read(&args[0]) {
        Ok(bytes) => SecretKey::from_bytes(bytes.as_slice().try_into()?),
        Err(_) => {
            let key = SecretKey::generate();
            std::fs::write(&args[0], key.to_bytes())?;
            key
        }
    };
    let client = Client::new(Endpoint::builder(presets::N0).secret_key(key).bind().await?);
    let answer = match args[1].as_str() {
        "pair" => {
            let (id, secret) = decode_code(&args[2]).ok_or_else(|| anyhow::anyhow!("bad code"))?;
            client.pair(id, &secret, &args[3]).await
        }
        _ => client.call(args[2].parse::<iroh::EndpointId>()?, &args[3], serde_json::from_str(&args[4])?).await,
    };
    println!("{answer}");
    client.close().await;
    Ok(())
}
