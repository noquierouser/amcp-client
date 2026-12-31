//! Tests of the OSC state against a real CasparCG.
//!
//! Like those in `real_casparcg.rs`, they are marked `#[ignore]` and must NEVER be pointed
//! at the CasparCG that is on air. Also, CasparCG sends OSC to the address it sees the
//! AMCP connection coming from, so they have to run where that address can reach them.
//! With the test server in a container, that means inside its own network:
//!
//! ```text
//! tools/casparcg-test/casparcg-test.sh start
//! CARGO_NETWORK=container:amcp-client-test AMCP_TEST_HOST=127.0.0.1 AMCP_TEST_PORT=5250 \
//!     tools/cargo.sh test --test real_osc -- --ignored
//! ```

use std::time::{Duration, Instant};

use amcp_client::command::{Clear, InfoLayer, Loadbg, OscSubscribe, OscUnsubscribe, Pause, Play, Resume, Stop};
use amcp_client::osc::{OscReceiver, OscState};
use amcp_client::{Client, Options, Transition, TransitionType};

const CLIP_10S: &str = "AMCP_TEST_10S";
const CLIP_3S: &str = "AMCP TEST 3S";
const STILL: &str = "AMCP_TEST_STILL";

/// The tests share one server, so they run one at a time.
static SERVER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Rig {
    client: Client,
    receiver: OscReceiver,
    state: OscState,
    port: u16,
}

impl Rig {
    /// Connects, clears the channels and subscribes to OSC.
    async fn start() -> Rig {
        let host =
            std::env::var("AMCP_TEST_HOST").expect("AMCP_TEST_HOST is missing: these tests need a real CasparCG");
        let amcp_port = std::env::var("AMCP_TEST_PORT")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(5250);
        let client = Client::new(Options::new(host, amcp_port));
        client
            .wait_connected(Duration::from_secs(10))
            .await
            .expect("could not connect to the test CasparCG");
        client.execute(Clear::channel(1)).await.unwrap();
        client.execute(Clear::channel(2)).await.unwrap();

        let receiver = OscReceiver::bind("0.0.0.0:0").await.unwrap();
        let port = receiver.port().unwrap();
        client.execute(OscSubscribe::new(port)).await.unwrap();
        let mut rig = Rig {
            client,
            receiver,
            state: OscState::new(),
            port,
        };
        // Wait until the channels look clean, in case another test left something.
        rig.until("both channels clean", |s| {
            [1, 2].iter().all(|n| {
                s.channel(*n)
                    .is_some_and(|c| c.layers().is_empty() && c.format().is_some())
            })
        })
        .await;
        rig
    }

    /// Receives packets until the state meets the condition.
    async fn until(&mut self, what: &str, ok: impl Fn(&OscState) -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            if ok(&self.state) {
                return;
            }
            match tokio::time::timeout_at(deadline, self.receiver.recv()).await {
                Ok(received) => {
                    self.state
                        .apply(&received.expect("an invalid OSC packet arrived").packet);
                }
                Err(_) => panic!("did not happen in time: {what}"),
            }
        }
    }

    /// Receives for a while and returns how many packets arrived.
    async fn listen(&mut self, time: Duration) -> usize {
        let deadline = tokio::time::Instant::now() + time;
        let mut count = 0;
        while let Ok(received) = tokio::time::timeout_at(deadline, self.receiver.recv()).await {
            self.state
                .apply(&received.expect("an invalid OSC packet arrived").packet);
            count += 1;
        }
        count
    }

    fn position(&self, channel: u32, layer: u32) -> Option<f64> {
        Some(self.state.channel(channel)?.layer(layer).foreground().time()?.0)
    }
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn the_state_of_both_channels_arrives_on_every_frame() {
    let _guard = SERVER.lock().await;
    let mut rig = Rig::start().await;
    for n in [1, 2] {
        let channel = rig.state.channel(n).unwrap();
        assert_eq!(channel.format(), Some("720p2500"));
        assert_eq!(channel.framerate(), Some((25, 1)));
    }
    // Two channels at 25 frames: about 50 packets per second.
    let count = rig.listen(Duration::from_secs(2)).await;
    assert!((85..=115).contains(&count), "{count} packets arrived in 2 s");
    let first = rig.state.channel(1).unwrap().time_tag().unwrap();
    rig.listen(Duration::from_millis(400)).await;
    assert!(
        rig.state.channel(1).unwrap().time_tag().unwrap() > first,
        "the counter does not advance"
    );
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn follows_a_clip_through_playback_pause_and_stop() {
    let _guard = SERVER.lock().await;
    let mut rig = Rig::start().await;
    rig.client.execute(Play::new(1, 10).clip(CLIP_10S)).await.unwrap();
    rig.until("the clip running", |s| {
        let fg = s.channel(1).unwrap().layer(10).foreground();
        fg.producer() == Some("ffmpeg") && fg.time().is_some_and(|t| t.0 > 0.2)
    })
    .await;
    {
        let fg = rig.state.channel(1).unwrap().layer(10).foreground();
        assert_eq!(fg.file_name(), Some(CLIP_10S));
        assert!(fg.file_path().unwrap().ends_with("AMCP_TEST_10S.mp4"));
        assert_eq!(fg.is_paused(), Some(false));
        assert_eq!(fg.is_looping(), Some(false));
        assert_eq!(fg.clip(), Some((0.0, 10.0)));
        assert_eq!(fg.time().unwrap().1, 10.0);
        assert_eq!(fg.frames_left(), None);
        assert!(rig.state.channel(1).unwrap().layer(10).background().is_empty());
        assert_eq!(rig.state.channel(1).unwrap().layers(), vec![10]);
        assert!(rig.state.channel(2).unwrap().layers().is_empty());
    }

    // Time advances in step with the clock.
    let before = rig.position(1, 10).unwrap();
    let clock = Instant::now();
    rig.listen(Duration::from_secs(1)).await;
    let advanced = rig.position(1, 10).unwrap() - before;
    let elapsed = clock.elapsed().as_secs_f64();
    assert!(
        (advanced - elapsed).abs() < 0.15,
        "advanced {advanced} s in {elapsed} s"
    );
    let remaining = rig
        .state
        .channel(1)
        .unwrap()
        .layer(10)
        .foreground()
        .remaining()
        .unwrap();
    assert!((remaining - (10.0 - rig.position(1, 10).unwrap())).abs() < 1e-6);

    rig.client.execute(Pause::new(1, 10)).await.unwrap();
    rig.until("the pause", |s| {
        s.channel(1).unwrap().layer(10).foreground().is_paused() == Some(true)
    })
    .await;
    rig.listen(Duration::from_millis(200)).await;
    let frozen = rig.position(1, 10).unwrap();
    rig.listen(Duration::from_millis(600)).await;
    assert_eq!(rig.position(1, 10), Some(frozen), "time kept running while paused");

    rig.client.execute(Resume::new(1, 10)).await.unwrap();
    rig.until("the resume", |s| {
        let fg = s.channel(1).unwrap().layer(10).foreground();
        fg.is_paused() == Some(false) && fg.time().is_some_and(|t| t.0 > frozen + 0.2)
    })
    .await;

    rig.client.execute(Stop::new(1, 10)).await.unwrap();
    rig.until("the stop", |s| {
        let fg = s.channel(1).unwrap().layer(10).foreground();
        fg.is_empty() && fg.time().is_none() && fg.file_name().is_none()
    })
    .await;
    // STOP leaves the layer reported, but empty.
    assert!(rig.state.channel(1).unwrap().layer(10).exists());
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn agrees_with_what_info_says() {
    let _guard = SERVER.lock().await;
    let mut rig = Rig::start().await;
    rig.client
        .execute(Play::new(2, 7).clip(CLIP_10S).seek(50).length(100).looping(true))
        .await
        .unwrap();
    rig.until("the clip running", |s| {
        s.channel(2)
            .unwrap()
            .layer(7)
            .foreground()
            .time()
            .is_some_and(|t| t.0 > 2.3)
    })
    .await;
    let fg = rig.state.channel(2).unwrap().layer(7).foreground();
    assert_eq!(fg.is_looping(), Some(true));
    // SEEK 50 LENGTH 100 at 25 frames: the section goes from 2 s to 6 s.
    assert_eq!(fg.clip(), Some((2.0, 4.0)));
    let (position, total) = fg.time().unwrap();
    assert_eq!(total, 10.0);
    assert!((fg.remaining().unwrap() - (6.0 - position)).abs() < 1e-6);

    let info = rig.client.execute(InfoLayer::new(2, 7)).await.unwrap();
    rig.listen(Duration::from_millis(100)).await;
    let by_info = info.layer(7).unwrap().foreground.file_time().unwrap().0;
    let by_osc = rig.position(2, 7).unwrap();
    assert!(
        (by_info - by_osc).abs() < 0.3,
        "INFO says {by_info} s and OSC says {by_osc} s"
    );
    assert_eq!(
        info.layer(7).unwrap().foreground.file_name(),
        fg_name(&rig, 2, 7).as_deref()
    );
}

fn fg_name(rig: &Rig, channel: u32, layer: u32) -> Option<String> {
    rig.state
        .channel(channel)?
        .layer(layer)
        .foreground()
        .file_name()
        .map(str::to_owned)
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn loadbg_auto_is_seen_coming_and_then_takes_over() {
    let _guard = SERVER.lock().await;
    let mut rig = Rig::start().await;
    rig.client.execute(Play::new(1, 10).clip(CLIP_3S)).await.unwrap();
    rig.client
        .execute(Loadbg::new(1, 10, CLIP_10S).auto(true))
        .await
        .unwrap();
    rig.until("the background loaded", |s| {
        let layer = s.channel(1).unwrap().layer(10);
        layer.background().file_name() == Some(CLIP_10S) && layer.foreground().frames_left().is_some()
    })
    .await;
    let layer = rig.state.channel(1).unwrap().layer(10);
    assert_eq!(layer.foreground().file_name(), Some(CLIP_3S));
    assert_eq!(layer.background().transition().unwrap().kind, "cut");
    let first = layer.foreground().frames_left().unwrap();
    assert!((1..=75).contains(&first), "frames_left = {first}");

    // The count goes down one frame per frame.
    rig.listen(Duration::from_millis(800)).await;
    let later = rig
        .state
        .channel(1)
        .unwrap()
        .layer(10)
        .foreground()
        .frames_left()
        .unwrap();
    assert!(
        (15..=25).contains(&(first - later)),
        "went from {first} to {later} in 0.8 s"
    );

    rig.until("the automatic takeover", |s| {
        s.channel(1).unwrap().layer(10).foreground().file_name() == Some(CLIP_10S)
    })
    .await;
    rig.until("the background empty", |s| {
        let layer = s.channel(1).unwrap().layer(10);
        layer.background().is_empty() && layer.foreground().frames_left().is_none()
    })
    .await;
    assert!(rig.position(1, 10).unwrap() < 1.0);
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn shows_the_progress_of_a_transition() {
    let _guard = SERVER.lock().await;
    let mut rig = Rig::start().await;
    rig.client.execute(Play::new(2, 5).clip(CLIP_10S)).await.unwrap();
    rig.until("the clip running", |s| {
        s.channel(2).unwrap().layer(5).foreground().producer() == Some("ffmpeg")
    })
    .await;
    let mix = Transition::new(TransitionType::Mix, 50);
    rig.client
        .execute(Play::new(2, 5).clip(STILL).transition(mix))
        .await
        .unwrap();
    rig.until("the transition running", |s| {
        s.channel(2)
            .unwrap()
            .layer(5)
            .foreground()
            .transition()
            .is_some_and(|t| t.frame.is_some_and(|f| f.0 >= 5))
    })
    .await;
    let fg = rig.state.channel(2).unwrap().layer(5).foreground();
    assert_eq!(fg.producer(), Some("transition"));
    let transition = fg.transition().unwrap();
    assert_eq!(transition.kind, "mix");
    assert_eq!(transition.producer, Some("image"));
    assert_eq!(transition.frame.unwrap().1, 50);

    rig.until("the end of the transition", |s| {
        let fg = s.channel(2).unwrap().layer(5).foreground();
        fg.producer() == Some("image") && fg.transition().is_none()
    })
    .await;
    let fg = rig.state.channel(2).unwrap().layer(5).foreground();
    assert!(fg.file_path().unwrap().ends_with("AMCP_TEST_STILL.png"));
    // A still reports neither name nor times.
    assert_eq!(fg.file_name(), None);
    assert_eq!(fg.time(), None);
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn clear_removes_the_layers_from_the_state() {
    let _guard = SERVER.lock().await;
    let mut rig = Rig::start().await;
    rig.client.execute(Play::new(1, 10).clip(CLIP_10S)).await.unwrap();
    rig.client.execute(Play::new(1, 20).clip(STILL)).await.unwrap();
    rig.client
        .execute(Play::new(2, 10).clip(CLIP_3S).looping(true))
        .await
        .unwrap();
    rig.until("the three layers", |s| {
        s.channel(1).unwrap().layers() == vec![10, 20] && s.channel(2).unwrap().layers() == vec![10]
    })
    .await;

    rig.client.execute(Clear::layer(1, 20)).await.unwrap();
    rig.until("layer 20 removed", |s| s.channel(1).unwrap().layers() == vec![10])
        .await;
    rig.client.execute(Clear::channel(1)).await.unwrap();
    rig.until("channel 1 empty", |s| s.channel(1).unwrap().layers().is_empty())
        .await;
    // The other channel is untouched.
    rig.listen(Duration::from_millis(200)).await;
    assert_eq!(fg_name(&rig, 2, 10).as_deref(), Some(CLIP_3S));
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn unsubscribe_stops_the_sending() {
    let _guard = SERVER.lock().await;
    let mut rig = Rig::start().await;
    assert!(rig.listen(Duration::from_millis(500)).await > 10);
    rig.client.execute(OscUnsubscribe::new(rig.port)).await.unwrap();
    rig.listen(Duration::from_millis(300)).await;
    assert_eq!(
        rig.listen(Duration::from_millis(700)).await,
        0,
        "OSC kept arriving after OSC UNSUBSCRIBE"
    );
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn the_subscription_dies_with_the_amcp_connection() {
    let _guard = SERVER.lock().await;
    let mut rig = Rig::start().await;
    assert!(rig.listen(Duration::from_millis(500)).await > 10);
    rig.client.disconnect();
    rig.listen(Duration::from_millis(500)).await;
    assert_eq!(
        rig.listen(Duration::from_millis(700)).await,
        0,
        "OSC kept arriving without an AMCP connection"
    );

    // On reconnecting it does not come back by itself: subscribe again.
    rig.client.connect();
    rig.client.wait_connected(Duration::from_secs(10)).await.unwrap();
    assert_eq!(
        rig.listen(Duration::from_millis(700)).await,
        0,
        "OSC came back without being asked"
    );
    rig.client.execute(OscSubscribe::new(rig.port)).await.unwrap();
    assert!(rig.listen(Duration::from_millis(500)).await > 10);
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn a_loaded_channel_arrives_in_several_packets_and_does_not_flicker() {
    let _guard = SERVER.lock().await;
    let mut rig = Rig::start().await;
    let layers: Vec<u32> = (1..=12).collect();
    for layer in &layers {
        rig.client
            .execute(Play::new(1, *layer as u16).clip(CLIP_10S).looping(true))
            .await
            .unwrap();
    }
    rig.until("the twelve layers running", |s| {
        let channel = s.channel(1).unwrap();
        channel.layers() == layers && layers.iter().all(|l| channel.layer(*l).foreground().time().is_some())
    })
    .await;

    // With twelve layers the channel state does not fit in one packet: CasparCG splits it
    // across several with the same counter. No layer may disappear in between.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
    let (mut packets, mut tags, mut last_tag) = (0, 0, None);
    while let Ok(received) = tokio::time::timeout_at(deadline, rig.receiver.recv()).await {
        let packet = received.unwrap().packet;
        if rig.state.apply(&packet) == vec![1] {
            packets += 1;
            if last_tag != packet.time_tag {
                tags += 1;
                last_tag = packet.time_tag;
            }
        }
        let channel = rig.state.channel(1).unwrap();
        assert_eq!(channel.layers(), layers);
        assert!(
            layers.iter().all(|l| channel.layer(*l).foreground().time().is_some()),
            "a layer lost its time"
        );
        assert_eq!(channel.format(), Some("720p2500"));
    }
    // One counter per frame. A test server that draws in software may not keep
    // 25 frames a second with twelve layers: 2.4.3 gives between 6 and 10.
    assert!((5..=30).contains(&tags), "{tags} frames in 1 s");
    assert!(
        packets >= tags * 2,
        "{packets} packets for {tags} frames: the state did not come split"
    );
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn with_the_option_the_subscription_comes_back_after_reconnecting() {
    let _guard = SERVER.lock().await;
    let host = std::env::var("AMCP_TEST_HOST").expect("AMCP_TEST_HOST is missing: these tests need a real CasparCG");
    let amcp_port = std::env::var("AMCP_TEST_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(5250);
    let receiver = OscReceiver::bind("0.0.0.0:0").await.unwrap();
    let port = receiver.port().unwrap();
    let client = Client::new(Options {
        osc_subscribe: Some(port),
        ..Options::new(host, amcp_port)
    });
    let mut events = client.events();
    client
        .wait_connected(Duration::from_secs(10))
        .await
        .expect("could not connect to the test CasparCG");
    let mut rig = Rig {
        client,
        receiver,
        state: OscState::new(),
        port,
    };

    // Nobody sent `OSC SUBSCRIBE` by hand, and the state is already arriving.
    assert!(rig.listen(Duration::from_millis(500)).await > 10);

    rig.client.disconnect();
    rig.listen(Duration::from_millis(500)).await;
    assert_eq!(
        rig.listen(Duration::from_millis(700)).await,
        0,
        "OSC kept arriving without an AMCP connection"
    );

    rig.client.connect();
    rig.client.wait_connected(Duration::from_secs(10)).await.unwrap();
    assert!(
        rig.listen(Duration::from_millis(500)).await > 10,
        "OSC did not come back after reconnecting"
    );
    while let Ok(event) = events.try_recv() {
        assert!(
            !matches!(event, amcp_client::Event::Warning(_)),
            "unexpected warning: {event:?}"
        );
    }
    rig.client.execute(OscUnsubscribe::new(rig.port)).await.unwrap();
}
