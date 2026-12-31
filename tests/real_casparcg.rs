//! Tests against a real CasparCG.
//!
//! They do not run with `cargo test`: they are marked `#[ignore]` because they need a
//! server. To run them, start the test server and ask for them by name:
//!
//! ```text
//! tools/casparcg-test/casparcg-test.sh start
//! AMCP_TEST_HOST=127.0.0.1 AMCP_TEST_PORT=5251 cargo test --test real_casparcg -- --ignored
//! ```
//!
//! NEVER point them at the CasparCG that is on air: they play, stop and clear
//! channels 1 and 2. They expect the media `casparcg-test.sh` generates.

use std::future::Future;
use std::time::{Duration, Instant};

use amcp_client::command::{
    Call, Cinf, Clear, ClipType, Cls, Custom, GetVersion, Info, InfoChannel, InfoLayer, Load, Loadbg, OscSubscribe,
    OscUnsubscribe, Pause, Play, ProducerInfo, Resume, Stop,
};
use amcp_client::{Client, Error, Options, ScaleMode, Transition, TransitionType, Tween, Version};

const CLIP_10S: &str = "AMCP_TEST_10S";
const CLIP_3S: &str = "AMCP TEST 3S";
const STILL: &str = "AMCP_TEST_STILL";

/// The tests share one server, so they run one at a time.
static SERVER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn connect() -> Client {
    let host = std::env::var("AMCP_TEST_HOST").expect("AMCP_TEST_HOST is missing: these tests need a real CasparCG");
    let port = std::env::var("AMCP_TEST_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(5250);
    let client = Client::new(Options {
        ping_interval: Some(Duration::from_secs(1)),
        ..Options::new(host, port)
    });
    client
        .wait_connected(Duration::from_secs(10))
        .await
        .expect("could not connect to the test CasparCG");
    // `INFO` lags a few frames behind `CLEAR`: wait until the channels really look empty,
    // so a test never reads what the previous one left behind.
    for channel in [1, 2] {
        client.execute(Clear::channel(channel)).await.unwrap();
        eventually(
            "the channel is empty",
            || async { client.execute(InfoChannel::new(channel)).await.unwrap() },
            |info| info.layers.is_empty(),
        )
        .await;
    }
    client
}

/// Repeats a query until it meets the condition, because CasparCG takes
/// a few frames to reflect a command in `INFO`.
async fn eventually<T, F, Fut>(what: &str, mut query: F, ok: impl Fn(&T) -> bool) -> T
where
    F: FnMut() -> Fut,
    Fut: Future<Output = T>,
{
    let start = Instant::now();
    loop {
        let value = query().await;
        if ok(&value) {
            return value;
        }
        assert!(
            start.elapsed() < Duration::from_secs(8),
            "did not happen in time: {what}"
        );
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
}

async fn foreground(client: &Client, channel: u16, layer: u16) -> ProducerInfo {
    let info = client.execute(InfoLayer::new(channel, layer)).await.unwrap();
    info.layer(layer.into())
        .map(|l| l.foreground.clone())
        .unwrap_or_default()
}

async fn background(client: &Client, channel: u16, layer: u16) -> ProducerInfo {
    let info = client.execute(InfoLayer::new(channel, layer)).await.unwrap();
    info.layer(layer.into())
        .map(|l| l.background.clone())
        .unwrap_or_default()
}

fn position(producer: &ProducerInfo) -> f64 {
    producer.file_time().map(|(now, _)| now).unwrap_or(-1.0)
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn connects_and_recognises_the_version() {
    let _guard = SERVER.lock().await;
    let client = connect().await;
    let info = client.server_version().unwrap();
    assert!(info.detected, "version not recognised: {}", info.full_version);
    assert_eq!(info.version, Version::V23);
    // AMCP_TEST_VERSION says which server the tests were pointed at: `2.4.` for a 2.4 one.
    let expected = std::env::var("AMCP_TEST_VERSION").unwrap_or_else(|_| "2.5.".to_owned());
    assert!(
        info.full_version.starts_with(&expected),
        "expected a {expected} server and it answered {}",
        info.full_version
    );
    assert_eq!(client.execute(GetVersion).await.unwrap(), info);
    let rtt = client.ping().await.unwrap();
    assert!(rtt < Duration::from_secs(1));
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn info_lists_the_channels() {
    let _guard = SERVER.lock().await;
    let client = connect().await;
    let channels = client.execute(Info).await.unwrap();
    assert_eq!(channels.len(), 2);
    assert_eq!(channels[0].channel, 1);
    assert_eq!(channels[0].format, "720p2500");
    assert_eq!(channels[0].frame_rate, Some(25.0));
    assert_eq!(channels[0].interlaced, Some(false));
    assert_eq!(channels[1].channel, 2);

    let channel = client.execute(InfoChannel::new(1)).await.unwrap();
    assert_eq!(channel.format.as_deref(), Some("720p2500"));
    assert_eq!(channel.framerate, Some((25, 1)));
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn cls_and_cinf_report_the_media() {
    let _guard = SERVER.lock().await;
    let client = connect().await;

    let clips = client.execute(Cls::new()).await.unwrap();
    let find = |name: &str| {
        clips
            .iter()
            .find(|c| c.clip == name)
            .unwrap_or_else(|| panic!("{name} is missing from {clips:?}"))
    };
    let long = find(CLIP_10S);
    assert_eq!(
        (long.kind, long.frames, long.frame_rate()),
        (ClipType::Movie, 250, Some(25.0))
    );
    assert_eq!(long.duration_seconds(), Some(10.0));
    assert!(long.size > 0 && long.datetime.is_some());
    let short = find(CLIP_3S);
    assert_eq!((short.kind, short.frames), (ClipType::Movie, 75));
    let still = find(STILL);
    assert_eq!((still.kind, still.frames, still.time_base), (ClipType::Still, 0, None));

    // A name with spaces goes in quotes.
    let info = client.execute(Cinf::new(CLIP_3S)).await.unwrap();
    assert_eq!(&info, short);

    // A missing file answers 501 with CasparCG 2.5.1 and scanner 1.4.0.
    let error = client.execute(Cinf::new("NO_EXISTE")).await.unwrap_err();
    assert_eq!(error.code(), Some(501), "{error}");
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn play_pause_resume_stop() {
    let _guard = SERVER.lock().await;
    let client = connect().await;

    client.execute(Play::new(1, 10).clip(CLIP_10S)).await.unwrap();
    let fg = eventually(
        "the clip advances",
        || foreground(&client, 1, 10),
        |fg| position(fg) > 0.2,
    )
    .await;
    assert_eq!(fg.producer(), Some("ffmpeg"));
    assert_eq!(fg.file_name(), Some(CLIP_10S));
    assert_eq!(fg.file_time().map(|(_, total)| total), Some(10.0));
    assert_eq!(fg.is_paused(), Some(false));
    assert_eq!(fg.is_looping(), Some(false));

    client.execute(Pause::new(1, 10)).await.unwrap();
    let paused = eventually(
        "it is paused",
        || foreground(&client, 1, 10),
        |fg| fg.is_paused() == Some(true),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    let still_paused = foreground(&client, 1, 10).await;
    assert!(
        (position(&still_paused) - position(&paused)).abs() < 0.1,
        "it must not advance while paused"
    );

    client.execute(Resume::new(1, 10)).await.unwrap();
    let resumed = eventually(
        "it advances again",
        || foreground(&client, 1, 10),
        |fg| position(fg) > position(&paused) + 0.2,
    )
    .await;
    assert_eq!(resumed.is_paused(), Some(false));

    client.execute(Stop::new(1, 10)).await.unwrap();
    eventually(
        "the layer is left empty",
        || foreground(&client, 1, 10),
        ProducerInfo::is_empty,
    )
    .await;
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn play_with_seek_loop_and_a_name_with_spaces() {
    let _guard = SERVER.lock().await;
    let client = connect().await;

    // SEEK 150 on a clip at 25 frames per second: it starts at second 6.
    client
        .execute(Play::new(1, 10).clip(CLIP_10S).seek(150).looping(true))
        .await
        .unwrap();
    let fg = eventually(
        "it starts ahead",
        || foreground(&client, 1, 10),
        |fg| position(fg) > 0.0,
    )
    .await;
    assert!((6.0..9.0).contains(&position(&fg)), "position {}", position(&fg));
    assert_eq!(fg.is_looping(), Some(true));

    client.execute(Play::new(1, 10).clip(CLIP_3S)).await.unwrap();
    eventually(
        "it switches to the clip with spaces",
        || foreground(&client, 1, 10),
        |fg| fg.file_name() == Some(CLIP_3S),
    )
    .await;

    // CALL on the clip on air: SEEK returns the requested frame.
    client.execute(Play::new(1, 10).clip(CLIP_10S)).await.unwrap();
    eventually(
        "long clip on air",
        || foreground(&client, 1, 10),
        |fg| fg.file_name() == Some(CLIP_10S),
    )
    .await;
    assert_eq!(
        client.execute(Call::new(1, 10, "SEEK").arg(200)).await.unwrap(),
        Some("200".to_owned())
    );
    eventually(
        "it jumps to second 8",
        || foreground(&client, 1, 10),
        |fg| position(fg) >= 8.0,
    )
    .await;
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn loadbg_leaves_it_waiting_and_play_takes_it_to_air() {
    let _guard = SERVER.lock().await;
    let client = connect().await;

    client.execute(Play::new(1, 10).clip(CLIP_10S)).await.unwrap();
    client.execute(Loadbg::new(1, 10, CLIP_3S)).await.unwrap();
    let bg = eventually("it is waiting", || background(&client, 1, 10), |bg| !bg.is_empty()).await;
    assert_eq!(bg.file_name(), Some(CLIP_3S));
    assert_eq!(foreground(&client, 1, 10).await.file_name(), Some(CLIP_10S));

    // PLAY with no clip takes to air what was waiting.
    client.execute(Play::new(1, 10)).await.unwrap();
    eventually(
        "it goes to air",
        || foreground(&client, 1, 10),
        |fg| fg.file_name() == Some(CLIP_3S),
    )
    .await;
    eventually(
        "the background is left empty",
        || background(&client, 1, 10),
        ProducerInfo::is_empty,
    )
    .await;
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn loadbg_auto_chains_when_the_clip_ends() {
    let _guard = SERVER.lock().await;
    let client = connect().await;

    client.execute(Play::new(1, 10).clip(CLIP_3S)).await.unwrap();
    client.execute(Loadbg::new(1, 10, CLIP_10S).auto(true)).await.unwrap();
    eventually(
        "short clip on air",
        || foreground(&client, 1, 10),
        |fg| fg.file_name() == Some(CLIP_3S),
    )
    .await;
    let start = Instant::now();
    eventually(
        "it chains by itself",
        || foreground(&client, 1, 10),
        |fg| fg.file_name() == Some(CLIP_10S),
    )
    .await;
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn load_leaves_the_clip_paused() {
    let _guard = SERVER.lock().await;
    let client = connect().await;

    client.execute(Load::new(1, 10).clip(CLIP_10S).seek(50)).await.unwrap();
    let fg = eventually(
        "it is loaded and paused",
        || foreground(&client, 1, 10),
        // SEEK 50 at 25 frames per second: paused at second 2. CasparCG takes
        // a few frames to report the position after answering the LOAD.
        |fg| fg.file_name() == Some(CLIP_10S) && fg.is_paused() == Some(true) && position(fg) == 2.0,
    )
    .await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    let later = foreground(&client, 1, 10).await;
    assert!((position(&later) - position(&fg)).abs() < 0.1, "LOAD must not advance");

    client.execute(Play::new(1, 10)).await.unwrap();
    eventually(
        "it starts with PLAY",
        || foreground(&client, 1, 10),
        |fg| fg.is_paused() == Some(false),
    )
    .await;
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn accepts_transitions_filters_and_scale_mode() {
    let _guard = SERVER.lock().await;
    let client = connect().await;

    client.execute(Play::new(1, 10).clip(CLIP_10S)).await.unwrap();
    for kind in TransitionType::ALL {
        let transition = Transition::new(*kind, 5).tween(Tween::InOutQuad);
        client
            .execute(Play::new(1, 10).clip(CLIP_3S).transition(transition))
            .await
            .unwrap();
    }
    for mode in ScaleMode::ALL {
        client
            .execute(Play::new(1, 10).clip(STILL).scale_mode(*mode))
            .await
            .unwrap();
    }
    client
        .execute(
            Play::new(1, 10)
                .clip(CLIP_10S)
                .v_filter("hflip")
                .a_filter("volume=0.5")
                .in_point(25)
                .length(50),
        )
        .await
        .unwrap();
    let fg = eventually(
        "clip with filters on air",
        || foreground(&client, 1, 10),
        |fg| fg.file_name() == Some(CLIP_10S),
    )
    .await;
    // IN 25 LENGTH 50 at 25 frames per second: a 2-second section from second 1.
    assert_eq!(fg.file_clip(), Some((1.0, 2.0)));
    client
        .execute(Play::new(1, 10).clip(CLIP_10S).out_point(100).seekable(1))
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn casparcg_errors_arrive_with_their_code() {
    let _guard = SERVER.lock().await;
    let client = connect().await;

    let error = client.execute(Play::new(1, 10).clip("NO_EXISTE")).await.unwrap_err();
    assert!(error.as_command().is_some_and(|e| e.is_not_found()), "{error}");

    // Names with quotes and backslashes arrive whole: CasparCG looks for the file and does not find it.
    let error = client
        .execute(Play::new(1, 10).clip(r#"odd "with" \slashes\"#))
        .await
        .unwrap_err();
    assert_eq!(error.code(), Some(404), "{error}");

    // CLEAR_ON_404 still answers 404, and leaves the layer without the previous clip.
    client.execute(Play::new(1, 10).clip(CLIP_10S)).await.unwrap();
    let error = client
        .execute(Play::new(1, 10).clip("NO_EXISTE").clear_on_404(true))
        .await
        .unwrap_err();
    assert_eq!(error.code(), Some(404));
    eventually(
        "the layer no longer shows the clip",
        || foreground(&client, 1, 10),
        |fg| fg.file_name().is_none(),
    )
    .await;

    // A channel that does not exist: CasparCG 2.5.1 answers 400 with the command echoed.
    let error = client.execute(Play::new(9, 10).clip(CLIP_10S)).await.unwrap_err();
    let command = error.as_command().unwrap();
    assert_eq!(command.code(), 400);
    assert!(command.response.data[0].contains("PLAY 9-10"));

    let error = client.execute(Custom::new("NOT_A_COMMAND")).await.unwrap_err();
    assert_eq!(error.code(), Some(400));

    // After the errors the connection keeps working.
    assert!(client.is_connected());
    client.execute(Play::new(1, 10).clip(CLIP_10S)).await.unwrap();
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn clear_empties_the_layer_or_the_channel_and_channels_are_independent() {
    let _guard = SERVER.lock().await;
    let client = connect().await;

    client.execute(Play::new(1, 10).clip(CLIP_10S)).await.unwrap();
    client.execute(Play::new(1, 20).clip(STILL)).await.unwrap();
    client
        .execute(Play::new(2, 10).clip(CLIP_3S).looping(true))
        .await
        .unwrap();
    let info = eventually(
        "two layers with content",
        || async { client.execute(InfoChannel::new(1)).await.unwrap() },
        |info| info.layers.iter().filter(|l| !l.foreground.is_empty()).count() == 2,
    )
    .await;
    assert_eq!(info.layers.iter().map(|l| l.layer).collect::<Vec<_>>(), vec![10, 20]);

    client.execute(Clear::layer(1, 10)).await.unwrap();
    eventually(
        "only layer 20 is left",
        || foreground(&client, 1, 10),
        ProducerInfo::is_empty,
    )
    .await;
    assert!(!foreground(&client, 1, 20).await.is_empty());

    client.execute(Clear::channel(1)).await.unwrap();
    eventually("channel 1 empty", || foreground(&client, 1, 20), ProducerInfo::is_empty).await;

    // Channel 2 noticed nothing.
    assert_eq!(foreground(&client, 2, 10).await.file_name(), Some(CLIP_3S));
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn osc_subscribe_and_unsubscribe() {
    let _guard = SERVER.lock().await;
    let client = connect().await;
    client.execute(OscSubscribe::new(6351)).await.unwrap();
    client.execute(OscUnsubscribe::new(6351)).await.unwrap();
    let error = client
        .execute(Custom::new("OSC SUBSCRIBE not_a_port"))
        .await
        .unwrap_err();
    assert_eq!(error.code(), Some(403), "{error}");
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn many_commands_at_once_are_matched_correctly() {
    let _guard = SERVER.lock().await;
    let client = connect().await;
    client
        .execute(Play::new(1, 10).clip(CLIP_10S).looping(true))
        .await
        .unwrap();

    // A mix of one-line, multi-line and XML responses, all in flight at once.
    let mut tasks = Vec::new();
    for n in 0..60u32 {
        let client = client.clone();
        tasks.push(tokio::spawn(async move {
            match n % 4 {
                0 => assert_eq!(client.execute(Info).await.unwrap().len(), 2),
                1 => assert_eq!(
                    client.execute(InfoChannel::new(1)).await.unwrap().framerate,
                    Some((25, 1))
                ),
                2 => assert!(client.execute(GetVersion).await.unwrap().detected),
                _ => {
                    let error = client
                        .execute(Play::new(2, 30).clip(format!("NO_EXISTE_{n}")))
                        .await
                        .unwrap_err();
                    let Error::Command(command) = error else {
                        panic!("{error}")
                    };
                    assert_eq!(command.code(), 404);
                    assert!(command.command.contains(&format!("NO_EXISTE_{n}")));
                }
            }
        }));
    }
    for task in tasks {
        task.await.unwrap();
    }
}
