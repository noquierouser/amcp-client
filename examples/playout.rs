//! A small tour: plays a clip, fades its opacity, queues the next clip in one
//! batch with a mixer change, and shows a template if one is named.
//!
//! ```text
//! cargo run --example playout -- 127.0.0.1 5250 AMB GO1080P25 [template]
//! ```
//!
//! It plays on channel 1, layers 10 and 20, and clears them at the end. Do not
//! point it at a CasparCG that is on air.

use std::time::Duration;

use amcp_client::command::{CgAdd, CgStop, Clear, InfoLayer, Loadbg, MixerClear, MixerOpacity, Play};
use amcp_client::{Batch, Client, Error, Options, Transition, TransitionType, Tween};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Error> {
    let mut args = std::env::args().skip(1);
    let host = args.next().unwrap_or_else(|| "127.0.0.1".to_owned());
    let port = args.next().and_then(|p| p.parse().ok()).unwrap_or(5250);
    let first = args.next().unwrap_or_else(|| "AMB".to_owned());
    let second = args.next().unwrap_or_else(|| first.clone());
    let template = args.next();

    let client = Client::new(Options::new(host, port));
    client.wait_connected(Duration::from_secs(10)).await?;
    let version = client
        .server_version()
        .map(|info| info.full_version)
        .unwrap_or_default();
    println!("connected to CasparCG {version}");

    // A clip, mixed in over one second.
    let mix = Transition::new(TransitionType::Mix, 25);
    client.execute(Play::new(1, 10).clip(&first).transition(mix)).await?;
    tokio::time::sleep(Duration::from_secs(2)).await;

    // Half opacity over one second, then read it back.
    client
        .execute(MixerOpacity::new(1, 10, 0.5).tween(25, Tween::InOutSine))
        .await?;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let opacity = client.execute(MixerOpacity::get(1, 10)).await?;
    println!("opacity is now {opacity}");

    // Two changes that take effect on the same frame: the next clip waits in
    // the background and the opacity goes back to full.
    let mut batch = Batch::new();
    let queued = batch.add(Loadbg::new(1, 10, &second).auto(true));
    batch.add(MixerOpacity::new(1, 10, 1.0));
    let result = client.execute_batch(batch).await?;
    result.get(&queued)?;
    println!("queued {second} to follow {first}");

    // A template over the clip, for three seconds.
    if let Some(template) = template {
        let data = r#"{"title":"amcp-client"}"#;
        client
            .execute(CgAdd::new(1, 20, &template).play_on_load(true).data(data))
            .await?;
        tokio::time::sleep(Duration::from_secs(3)).await;
        client.execute(CgStop::new(1, 20)).await?;
    }

    let info = client.execute(InfoLayer::new(1, 10)).await?;
    if let Some(layer) = info.layer(10) {
        // A still has no file name in `INFO`: there the kind of producer is shown.
        let name = |slot: &amcp_client::command::ProducerInfo| slot.file_name().or(slot.producer()).map(str::to_owned);
        println!(
            "on air: {:?}, next: {:?}",
            name(&layer.foreground),
            name(&layer.background)
        );
    }

    client.execute(Clear::layer(1, 10)).await?;
    client.execute(Clear::layer(1, 20)).await?;
    client.execute(MixerClear::layer(1, 10)).await?;
    Ok(())
}
