//! Connects to a CasparCG, prints the connection events and queries `INFO`
//! every two seconds. Useful to watch reconnection live: just restart
//! CasparCG while it runs.
//!
//! ```text
//! cargo run --example monitor -- 127.0.0.1 5250
//! ```

use std::time::Duration;

use amcp_client::command::Info;
use amcp_client::{Client, Options};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let mut args = std::env::args().skip(1);
    let host = args.next().unwrap_or_else(|| "127.0.0.1".to_owned());
    let port = args.next().and_then(|p| p.parse().ok()).unwrap_or(5250);

    let client = Client::new(Options {
        ping_interval: Some(Duration::from_secs(2)),
        reconnect_delay: Duration::from_secs(1),
        ..Options::new(host, port)
    });
    let mut events = client.events();
    tokio::spawn(async move {
        while let Ok(event) = events.recv().await {
            println!("event: {event:?}");
        }
    });

    loop {
        match client.execute(Info).await {
            Ok(channels) => println!("INFO: {} channels", channels.len()),
            Err(error) => println!("INFO failed: {error}"),
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}
