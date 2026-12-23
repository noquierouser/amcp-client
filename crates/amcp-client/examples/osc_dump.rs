//! Se suscribe al estado OSC de un CasparCG y muestra lo que llega.
//!
//! ```text
//! cargo run --example osc_dump -- 127.0.0.1 5250 [segundos] [comando AMCP...]
//! ```
//!
//! CasparCG manda el OSC a la dirección desde la que ve llegar la conexión AMCP, así
//! que este programa tiene que correr donde esa dirección lo alcance.

use std::collections::BTreeMap;
use std::time::Duration;

use amcp_client::command::{Custom, OscSubscribe};
use amcp_client::osc::OscReceiver;
use amcp_client::{Client, Options};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let host = args.next().unwrap_or_else(|| "127.0.0.1".to_owned());
    let port = args.next().and_then(|p| p.parse().ok()).unwrap_or(5250);
    let seconds: f64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(3.0);
    let commands: Vec<String> = args.collect();

    let mut receiver = OscReceiver::bind("0.0.0.0:0").await?;
    let client = Client::new(Options::new(host, port));
    client.wait_connected(Duration::from_secs(10)).await?;
    for command in &commands {
        let response = client.execute(Custom::new(command.as_str())).await;
        println!("# {command} -> {:?}", response.map(|r| r.code));
    }
    client.execute(OscSubscribe::new(receiver.port()?)).await?;

    let mut packets = 0u32;
    let mut bytes_per_tag: BTreeMap<u64, u32> = BTreeMap::new();
    let mut last: BTreeMap<String, String> = BTreeMap::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs_f64(seconds);
    while let Ok(received) = tokio::time::timeout_at(deadline, receiver.recv()).await {
        let received = received?;
        packets += 1;
        let tag = received.packet.time_tag.unwrap_or(0);
        *bytes_per_tag.entry(tag).or_default() += 1;
        for message in received.packet.messages {
            let text = format!("{:?}", message.args);
            if last.get(&message.address) != Some(&text) {
                println!("[{tag}] {} {text}", message.address);
                last.insert(message.address, text);
            }
        }
    }
    let tags = bytes_per_tag.len();
    println!("# {packets} paquetes en {tags} estados; {} rutas distintas", last.len());
    if let (Some(first), Some(last)) = (bytes_per_tag.keys().next(), bytes_per_tag.keys().last()) {
        println!("# contador del lote: de {first} a {last}");
    }
    Ok(())
}
