//! Tests of the commands beyond playback against a real CasparCG: `MIXER`,
//! templates, sources that are not files, batches, stored data, thumbnails
//! and the commands about the server itself.
//!
//! They do not run with `cargo test`: they are marked `#[ignore]` because they need a
//! server. To run them, start the test server and ask for them by name:
//!
//! ```text
//! tools/casparcg-test/casparcg-test.sh start
//! AMCP_TEST_HOST=127.0.0.1 AMCP_TEST_PORT=5251 cargo test --test real_commands -- --ignored
//! ```
//!
//! NEVER point them at the CasparCG that is on air: they play, clear, change the
//! video format of the channels and restart the server. They expect the media and
//! the template `casparcg-test.sh` puts in place.

use std::future::Future;
use std::time::{Duration, Instant};

use amcp_client::command::{
    Add, Anchor, BlendMode, Bye, Callbg, CgAdd, CgClear, CgInfo, CgInvoke, CgNext, CgPlay, CgRemove, CgStop, CgUpdate,
    ChannelInfo, Chroma, Clear, ClearAll, ClipRect, Crop, Custom, DataList, DataRemove, DataRetrieve, DataStore, Fill,
    Fls, GetLogLevel, GlGc, GlInfo, Info, InfoChannel, InfoConfig, InfoLayer, InfoPaths, InfoSystem, Kill, Levels,
    Loadbg, LoadbgRoute, Lock, LogCategory, LogCategoryKind, LogLevel, MixerAnchor, MixerBlend, MixerBrightness,
    MixerChroma, MixerClear, MixerClip, MixerCommit, MixerContrast, MixerCrop, MixerFill, MixerGrid, MixerInvert,
    MixerKeyer, MixerLevels, MixerMastervolume, MixerMipmap, MixerOpacity, MixerPerspective, MixerRotation,
    MixerSaturation, MixerStraightAlphaOutput, MixerVolume, Perspective, Play, PlayDecklink, PlayHtml, PlayRoute,
    Print, Remove, Restart, RouteMode, Set, SetLogLevel, Swap, ThumbnailGenerate, ThumbnailGenerateAll, ThumbnailList,
    ThumbnailRetrieve, Tls,
};
use amcp_client::{Batch, Client, Error, Options, Tween};

const CLIP_10S: &str = "AMCP_TEST_10S";
const STILL: &str = "AMCP_TEST_STILL";
const TEMPLATE: &str = "amcp_test";

/// The tests share one server, so they run one at a time.
static SERVER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn options() -> Options {
    let host = std::env::var("AMCP_TEST_HOST").expect("AMCP_TEST_HOST is missing: these tests need a real CasparCG");
    let port = std::env::var("AMCP_TEST_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(5250);
    Options {
        ping_interval: Some(Duration::from_secs(1)),
        ..Options::new(host, port)
    }
}

async fn connect() -> Client {
    let client = Client::new(options());
    // Long enough for a server that another test has just restarted.
    client
        .wait_connected(Duration::from_secs(60))
        .await
        .expect("could not connect to the test CasparCG");
    for channel in [1, 2] {
        client.execute(Clear::channel(channel)).await.unwrap();
        client.execute(MixerClear::channel(channel)).await.unwrap();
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
/// a few frames to reflect a command.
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

fn code(result: Result<impl std::fmt::Debug, Error>) -> u16 {
    match result {
        Err(Error::Command(error)) => error.code(),
        other => panic!("expected an error response from CasparCG and got {other:?}"),
    }
}

/// The text of everything under the foreground of a layer, to look for a producer name.
fn foreground_producers(info: &ChannelInfo, layer: u32) -> Vec<String> {
    fn collect(node: &amcp_client::command::Node, out: &mut Vec<String>) {
        if node.name == "producer" {
            out.push(node.text.clone());
        }
        for child in &node.children {
            collect(child, out);
        }
    }
    let mut out = Vec::new();
    if let Some(layer) = info.layer(layer) {
        collect(&layer.foreground.node, &mut out);
    }
    out
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn mixer_settings_are_written_and_read_back() {
    let _guard = SERVER.lock().await;
    let client = connect().await;
    client
        .execute(Play::new(1, 10).clip(CLIP_10S).looping(true))
        .await
        .unwrap();

    // Defaults.
    assert_eq!(client.execute(MixerOpacity::get(1, 10)).await.unwrap(), 1.0);
    assert_eq!(client.execute(MixerVolume::get(1, 10)).await.unwrap(), 1.0);
    assert_eq!(client.execute(MixerBrightness::get(1, 10)).await.unwrap(), 1.0);
    assert_eq!(client.execute(MixerSaturation::get(1, 10)).await.unwrap(), 1.0);
    assert_eq!(client.execute(MixerContrast::get(1, 10)).await.unwrap(), 1.0);
    assert_eq!(client.execute(MixerRotation::get(1, 10)).await.unwrap(), 0.0);
    assert!(!client.execute(MixerKeyer::get(1, 10)).await.unwrap());
    assert!(!client.execute(MixerInvert::get(1, 10)).await.unwrap());
    assert_eq!(client.execute(MixerBlend::get(1, 10)).await.unwrap(), BlendMode::Normal);
    assert_eq!(
        client.execute(MixerFill::get(1, 10)).await.unwrap(),
        Fill::new(0.0, 0.0, 1.0, 1.0)
    );
    assert_eq!(
        client.execute(MixerClip::get(1, 10)).await.unwrap(),
        ClipRect::new(0.0, 0.0, 1.0, 1.0)
    );
    assert_eq!(
        client.execute(MixerAnchor::get(1, 10)).await.unwrap(),
        Anchor::new(0.0, 0.0)
    );
    assert_eq!(
        client.execute(MixerCrop::get(1, 10)).await.unwrap(),
        Crop::new(0.0, 0.0, 1.0, 1.0)
    );
    assert_eq!(
        client.execute(MixerLevels::get(1, 10)).await.unwrap(),
        Levels::new(0.0, 1.0, 1.0, 0.0, 1.0)
    );
    assert_eq!(
        client.execute(MixerPerspective::get(1, 10)).await.unwrap(),
        Perspective::new(0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0)
    );
    assert!(!client.execute(MixerChroma::get(1, 10)).await.unwrap().enable);
    assert_eq!(client.execute(MixerMastervolume::get(1)).await.unwrap(), 1.0);

    // Each one written and read back.
    let chroma = Chroma {
        enable: true,
        target_hue: 120.0,
        hue_width: 0.25,
        min_saturation: 0.5,
        min_brightness: 0.25,
        softness: 0.125,
        spill_suppress: 0.5,
        spill_suppress_saturation: 0.75,
        show_mask: true,
    };
    let fill = Fill::new(0.25, 0.25, 0.5, 0.5);
    let clip = ClipRect::new(0.125, 0.125, 0.75, 0.75);
    let anchor = Anchor::new(0.5, 0.5);
    let crop = Crop::new(0.125, 0.25, 0.875, 0.75);
    let levels = Levels::new(0.125, 0.875, 1.5, 0.25, 0.75);
    let perspective = Perspective::new(0.125, 0.0, 0.875, 0.0, 1.0, 1.0, 0.0, 1.0);

    client.execute(MixerOpacity::new(1, 10, 0.5)).await.unwrap();
    client.execute(MixerVolume::new(1, 10, 0.25)).await.unwrap();
    client.execute(MixerBrightness::new(1, 10, 0.75)).await.unwrap();
    client.execute(MixerSaturation::new(1, 10, 0.5)).await.unwrap();
    client.execute(MixerContrast::new(1, 10, 1.5)).await.unwrap();
    client.execute(MixerRotation::new(1, 10, 45.0)).await.unwrap();
    client.execute(MixerKeyer::new(1, 10, true)).await.unwrap();
    client.execute(MixerInvert::new(1, 10, true)).await.unwrap();
    client.execute(MixerChroma::new(1, 10, chroma)).await.unwrap();
    client.execute(MixerFill::new(1, 10, fill)).await.unwrap();
    client.execute(MixerClip::new(1, 10, clip)).await.unwrap();
    client.execute(MixerAnchor::new(1, 10, anchor)).await.unwrap();
    client.execute(MixerCrop::new(1, 10, crop)).await.unwrap();
    client.execute(MixerLevels::new(1, 10, levels)).await.unwrap();
    client.execute(MixerPerspective::new(1, 10, perspective)).await.unwrap();
    client.execute(MixerMastervolume::new(1, 0.5)).await.unwrap();

    eventually(
        "the opacity changes",
        || async { client.execute(MixerOpacity::get(1, 10)).await.unwrap() },
        |value| *value == 0.5,
    )
    .await;
    assert_eq!(client.execute(MixerVolume::get(1, 10)).await.unwrap(), 0.25);
    assert_eq!(client.execute(MixerBrightness::get(1, 10)).await.unwrap(), 0.75);
    assert_eq!(client.execute(MixerSaturation::get(1, 10)).await.unwrap(), 0.5);
    assert_eq!(client.execute(MixerContrast::get(1, 10)).await.unwrap(), 1.5);
    assert_eq!(client.execute(MixerRotation::get(1, 10)).await.unwrap(), 45.0);
    assert!(client.execute(MixerKeyer::get(1, 10)).await.unwrap());
    assert!(client.execute(MixerInvert::get(1, 10)).await.unwrap());
    assert_eq!(client.execute(MixerChroma::get(1, 10)).await.unwrap(), chroma);
    assert_eq!(client.execute(MixerFill::get(1, 10)).await.unwrap(), fill);
    assert_eq!(client.execute(MixerClip::get(1, 10)).await.unwrap(), clip);
    assert_eq!(client.execute(MixerAnchor::get(1, 10)).await.unwrap(), anchor);
    assert_eq!(client.execute(MixerCrop::get(1, 10)).await.unwrap(), crop);
    assert_eq!(client.execute(MixerLevels::get(1, 10)).await.unwrap(), levels);
    assert_eq!(client.execute(MixerPerspective::get(1, 10)).await.unwrap(), perspective);
    assert_eq!(client.execute(MixerMastervolume::get(1)).await.unwrap(), 0.5);

    // Every blend mode is a name CasparCG knows and gives back.
    for mode in BlendMode::ALL {
        client.execute(MixerBlend::new(1, 10, *mode)).await.unwrap();
        let read = eventually(
            "the blend mode changes",
            || async { client.execute(MixerBlend::get(1, 10)).await.unwrap() },
            |read| read == mode,
        )
        .await;
        assert_eq!(read, *mode);
    }

    // `MIXER CLEAR` brings the layer back to its defaults; the master volume is not part of it.
    client.execute(MixerClear::layer(1, 10)).await.unwrap();
    eventually(
        "the settings go back to their defaults",
        || async { client.execute(MixerOpacity::get(1, 10)).await.unwrap() },
        |value| *value == 1.0,
    )
    .await;
    assert_eq!(
        client.execute(MixerFill::get(1, 10)).await.unwrap(),
        Fill::new(0.0, 0.0, 1.0, 1.0)
    );
    assert_eq!(client.execute(MixerBlend::get(1, 10)).await.unwrap(), BlendMode::Normal);
    client.execute(MixerMastervolume::new(1, 1.0)).await.unwrap();
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn mixer_changes_can_be_animated_and_deferred() {
    let _guard = SERVER.lock().await;
    let client = connect().await;
    client
        .execute(Play::new(1, 10).clip(CLIP_10S).looping(true))
        .await
        .unwrap();

    // Animated: two seconds from 1 to 0. Half way the value is in between.
    client
        .execute(MixerOpacity::new(1, 10, 0.0).tween(50, Tween::Linear))
        .await
        .unwrap();
    let middle = eventually(
        "the opacity is on its way",
        || async { client.execute(MixerOpacity::get(1, 10)).await.unwrap() },
        |value| *value < 0.9,
    )
    .await;
    assert!(middle > 0.0, "the change was not animated: it was already at {middle}");
    eventually(
        "the opacity arrives",
        || async { client.execute(MixerOpacity::get(1, 10)).await.unwrap() },
        |value| *value == 0.0,
    )
    .await;

    // Deferred: nothing changes until `MIXER COMMIT`.
    client.execute(MixerOpacity::new(1, 10, 0.5).defer(true)).await.unwrap();
    client
        .execute(MixerFill::new(1, 10, Fill::new(0.5, 0.5, 0.5, 0.5)).defer(true))
        .await
        .unwrap();
    client
        .execute(MixerBlend::new(1, 10, BlendMode::Screen).defer(true))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(client.execute(MixerOpacity::get(1, 10)).await.unwrap(), 0.0);
    assert_eq!(
        client.execute(MixerFill::get(1, 10)).await.unwrap(),
        Fill::new(0.0, 0.0, 1.0, 1.0)
    );

    client.execute(MixerCommit::new(1)).await.unwrap();
    eventually(
        "the deferred changes are applied",
        || async { client.execute(MixerOpacity::get(1, 10)).await.unwrap() },
        |value| *value == 0.5,
    )
    .await;
    assert_eq!(
        client.execute(MixerFill::get(1, 10)).await.unwrap(),
        Fill::new(0.5, 0.5, 0.5, 0.5)
    );
    assert_eq!(client.execute(MixerBlend::get(1, 10)).await.unwrap(), BlendMode::Screen);

    // The grid places the first layers side by side.
    client.execute(MixerGrid::new(1, 2)).await.unwrap();
    eventually(
        "the grid is applied",
        || async { client.execute(MixerFill::get(1, 1)).await.unwrap() },
        |fill| *fill == Fill::new(0.0, 0.0, 0.5, 0.5),
    )
    .await;
    assert_eq!(
        client.execute(MixerFill::get(1, 2)).await.unwrap(),
        Fill::new(0.5, 0.0, 0.5, 0.5)
    );
    client.execute(MixerClear::channel(1)).await.unwrap();
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn templates() {
    let _guard = SERVER.lock().await;
    let client = connect().await;

    // Without a template on the layer there is nothing to drive.
    assert_eq!(code(client.execute(CgStop::new(1, 20)).await), 403);
    assert_eq!(code(client.execute(CgAdd::new(1, 20, "no_such_template")).await), 404);

    client
        .execute(
            CgAdd::new(1, 20, TEMPLATE)
                .play_on_load(true)
                .data(r#"{"name":"Ana \"la jefa\"","path":"c:\\x"}"#),
        )
        .await
        .unwrap();
    let info = eventually(
        "the template is on the layer",
        || async { client.execute(InfoLayer::new(1, 20)).await.unwrap() },
        |info| info.layer(20).is_some_and(|layer| !layer.foreground.is_empty()),
    )
    .await;
    assert!(
        foreground_producers(&info, 20).iter().any(|name| name == "html"),
        "expected an html producer: {:?}",
        foreground_producers(&info, 20)
    );

    client
        .execute(CgUpdate::new(1, 20, r#"{"name":"Berta"}"#))
        .await
        .unwrap();
    client.execute(CgNext::new(1, 20)).await.unwrap();
    client.execute(CgPlay::new(1, 20)).await.unwrap();
    // The HTML producer of 2.5.1 answers an invoke with an empty line.
    client.execute(CgInvoke::new(1, 20, "history()")).await.unwrap();
    client.execute(CgStop::new(1, 20)).await.unwrap();
    client.execute(CgRemove::new(1, 20)).await.unwrap();

    client.execute(CgAdd::new(1, 20, TEMPLATE).cg_layer(2)).await.unwrap();
    client.execute(CgClear::new(1, 20)).await.unwrap();
    eventually(
        "the layer is empty again",
        || async { client.execute(InfoLayer::new(1, 20)).await.unwrap() },
        |info| info.layer(20).is_none_or(|layer| layer.foreground.is_empty()),
    )
    .await;

    // `CG INFO` is gone in 2.5.
    assert_eq!(code(client.execute(CgInfo::new(1, 20)).await), 400);
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn sources_that_are_not_files() {
    let _guard = SERVER.lock().await;
    let client = connect().await;

    // A web page. The address has a space: it only arrives whole if it is quoted.
    client
        .execute(PlayHtml::new(1, 30, "http://127.0.0.1:1/not there?a=b c"))
        .await
        .unwrap();
    let info = eventually(
        "the page is on the layer",
        || async { client.execute(InfoLayer::new(1, 30)).await.unwrap() },
        |info| info.layer(30).is_some(),
    )
    .await;
    assert!(foreground_producers(&info, 30).iter().any(|name| name == "html"));

    // The picture of a layer of the other channel.
    client.execute(Play::new(2, 10).clip(STILL)).await.unwrap();
    client.execute(PlayRoute::layer(1, 40, 2, 10)).await.unwrap();
    let info = eventually(
        "the route is on the layer",
        || async { client.execute(InfoLayer::new(1, 40)).await.unwrap() },
        |info| info.layer(40).is_some_and(|l| l.foreground.producer() == Some("route")),
    )
    .await;
    let route = &info.layer(40).unwrap().foreground.node;
    assert_eq!(route.text_at("route/channel"), Some("2"));
    assert_eq!(route.text_at("route/layer"), Some("10"));

    // The whole channel, loaded in the background with its options.
    client
        .execute(LoadbgRoute::channel(1, 41, 2).frames_delay(2))
        .await
        .unwrap();
    client
        .execute(LoadbgRoute::layer(1, 42, 2, 10).mode(RouteMode::Background))
        .await
        .unwrap();
    let info = eventually(
        "the route is in the background",
        || async { client.execute(InfoChannel::new(1)).await.unwrap() },
        |info| info.layer(41).is_some() && info.layer(42).is_some(),
    )
    .await;
    let background = &info.layer(41).unwrap().background.node;
    assert_eq!(background.text_at("route/channel"), Some("2"));
    assert_eq!(background.text_at("route/layer"), None);

    // The test server has no DeckLink card: CasparCG understands the command
    // and fails to open the device.
    assert_eq!(
        code(client.execute(PlayDecklink::new(1, 50, 1).format("720p2500")).await),
        403
    );
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn a_batch_is_answered_command_by_command() {
    let _guard = SERVER.lock().await;
    let client = connect().await;

    let mut batch = Batch::new();
    let play = batch.add(Play::new(1, 10).clip(CLIP_10S).looping(true));
    let still = batch.add(Play::new(1, 11).clip(STILL));
    let fade = batch.add(MixerOpacity::new(1, 11, 0.5));
    let opacity = batch.add(MixerOpacity::get(1, 11));
    let result = client.execute_batch(batch).await.unwrap();

    result.ok().unwrap();
    assert!(!result.is_partial());
    assert_eq!(result.commit().map(|commit| commit.text.as_str()), Some("COMMIT OK"));
    result.get(&play).unwrap();
    result.get(&still).unwrap();
    result.get(&fade).unwrap();
    // Inside a batch the query sees the value the batch itself is setting.
    assert_eq!(result.get(&opacity).unwrap(), 0.5);

    let info = eventually(
        "both layers play",
        || async { client.execute(InfoChannel::new(1)).await.unwrap() },
        |info| info.layer(10).is_some() && info.layer(11).is_some(),
    )
    .await;
    assert_eq!(info.layers.len(), 2);
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn a_batch_with_failures_says_which_ones() {
    let _guard = SERVER.lock().await;
    let client = connect().await;

    let mut batch = Batch::new();
    let good = batch.add(Play::new(1, 10).clip(CLIP_10S));
    let missing = batch.add(Play::new(1, 11).clip("NO_SUCH_FILE"));
    let unknown = batch.add(Custom::new("NOT_A_COMMAND"));
    let also_good = batch.add(MixerOpacity::new(1, 10, 0.5));
    let result = client.execute_batch(batch).await.unwrap();

    assert!(result.is_partial(), "commit: {:?}", result.commit());
    result.get(&good).unwrap();
    result.get(&also_good).unwrap();
    assert_eq!(code(result.get(&missing)), 404);
    assert_eq!(code(result.get(&unknown)), 400);
    assert!(result.ok().is_err());

    // Only one command gets through: CasparCG sends no `COMMIT` response, and
    // the batch still ends at once.
    let mut batch = Batch::new();
    let good = batch.add(Play::new(1, 12).clip(STILL));
    batch.add(Custom::new("NOT_A_COMMAND"));
    batch.add(Custom::new("NEITHER_IS_THIS"));
    let started = Instant::now();
    let result = client.execute_batch(batch).await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(result.commit().is_none());
    result.get(&good).unwrap();

    // The connection is left in good order: no batch stays open.
    client.execute(Play::new(1, 13).clip(STILL)).await.unwrap();
    tokio::time::sleep(Duration::from_secs(6)).await;
    client.execute(Info).await.unwrap();
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn stored_data() {
    let _guard = SERVER.lock().await;
    let client = connect().await;
    let name = "amcp-client/test one";
    let data = "{\"title\":\"Ana \\\"la jefa\\\"\",\"path\":\"c:\\\\x\"}";

    let _ = client.execute(DataRemove::new(name)).await;
    client.execute(DataStore::new(name, data)).await.unwrap();
    let list = client.execute(DataList::new()).await.unwrap();
    assert!(
        list.iter().any(|entry| entry == "AMCP-CLIENT/TEST ONE"),
        "the name is not in the list: {list:?}"
    );
    let sub = client
        .execute(DataList::new().sub_directory("amcp-client"))
        .await
        .unwrap();
    assert!(sub.iter().any(|entry| entry.ends_with("TEST ONE")), "{sub:?}");
    assert_eq!(client.execute(DataRetrieve::new(name)).await.unwrap(), data);

    // Several lines survive the round trip.
    client.execute(DataStore::new(name, "line 1\nline 2")).await.unwrap();
    assert_eq!(client.execute(DataRetrieve::new(name)).await.unwrap(), "line 1\nline 2");

    // The stored data feeds a template by name.
    client.execute(CgAdd::new(1, 20, TEMPLATE).data(name)).await.unwrap();

    client.execute(DataRemove::new(name)).await.unwrap();
    assert_eq!(code(client.execute(DataRetrieve::new(name)).await), 404);
    assert_eq!(code(client.execute(DataRemove::new(name)).await), 404);
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn thumbnails() {
    let _guard = SERVER.lock().await;
    let client = connect().await;

    let list = client.execute(ThumbnailList::new()).await.unwrap();
    let entry = list
        .iter()
        .find(|entry| entry.name == CLIP_10S)
        .unwrap_or_else(|| panic!("the clip has no thumbnail: {list:?}"));
    assert!(entry.changed.is_some(), "date not understood: {}", entry.raw);
    assert!(
        entry.size.is_some_and(|size| size > 0),
        "size not understood: {}",
        entry.raw
    );
    assert!(list.iter().any(|entry| entry.name == "AMCP TEST 3S"));

    let image = client.execute(ThumbnailRetrieve::new(CLIP_10S)).await.unwrap();
    assert!(
        image.starts_with("iVBOR"),
        "it is not a PNG in base64: {}",
        &image[..image.len().min(40)]
    );
    assert!(!image.contains(char::is_whitespace));
    let spaced = client.execute(ThumbnailRetrieve::new("AMCP TEST 3S")).await.unwrap();
    assert!(spaced.starts_with("iVBOR"));

    client.execute(ThumbnailGenerate::new(CLIP_10S)).await.unwrap();
    client.execute(ThumbnailGenerateAll).await.unwrap();
    assert!(client.execute(ThumbnailRetrieve::new("NO_SUCH_FILE")).await.is_err());
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn configuration_paths_and_lists() {
    let _guard = SERVER.lock().await;
    let client = connect().await;

    let config = client.execute(InfoConfig).await.unwrap();
    assert_eq!(config.log_level, Some(LogLevel::Info));
    assert_eq!(config.media_path.as_deref(), Some("/casparcg/media/"));
    assert_eq!(config.template_path.as_deref(), Some("/casparcg/template/"));
    assert_eq!(config.channels.len(), 2);
    assert_eq!(config.channels[0].video_mode.as_deref(), Some("720p2500"));
    assert!(config.channels[0].consumers.is_empty());
    assert_eq!(config.controllers, vec![(5250, "AMCP".to_owned())]);
    assert_eq!(config.media_server, Some(("localhost".to_owned(), 8000)));
    assert!(config.xml.contains("<configuration>"));

    let paths = client.execute(InfoPaths).await.unwrap();
    assert_eq!(paths.media.as_deref(), Some("/casparcg/media/"));
    assert_eq!(paths.log.as_deref(), Some("/casparcg/log/"));
    assert_eq!(paths.data.as_deref(), Some("/casparcg/data/"));
    assert_eq!(paths.template.as_deref(), Some("/casparcg/template/"));
    assert_eq!(paths.initial.as_deref(), Some("/casparcg/"));

    let templates = client.execute(Tls::new()).await.unwrap();
    assert!(
        templates
            .iter()
            .any(|line| line.to_ascii_lowercase().contains(TEMPLATE)),
        "the template is not listed: {templates:?}"
    );
    // Media scanner 1.4.0 no longer lists fonts.
    assert_eq!(code(client.execute(Fls).await), 501);

    let gl = client.execute(GlInfo).await.unwrap();
    assert!(gl.contains("<gl>"), "{gl}");
    client.execute(GlGc).await.unwrap();

    // The `INFO` variants older servers had are read by 2.5 as a plain `INFO`.
    let old = client.execute(InfoSystem).await.unwrap();
    assert!(old.contains("720p2500"), "{old}");
    // The other commands that are gone are refused.
    assert_eq!(code(client.execute(MixerMipmap::new(1, 10, true)).await), 400);
    assert_eq!(code(client.execute(MixerStraightAlphaOutput::new(1, true)).await), 400);
    assert_eq!(
        code(client.execute(LogCategory::new(LogCategoryKind::Calltrace, true)).await),
        400
    );
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn log_level_video_format_and_locks() {
    let _guard = SERVER.lock().await;
    let client = connect().await;

    assert_eq!(client.execute(GetLogLevel).await.unwrap(), LogLevel::Info);
    client.execute(SetLogLevel::new(LogLevel::Debug)).await.unwrap();
    assert_eq!(client.execute(GetLogLevel).await.unwrap(), LogLevel::Debug);
    client.execute(SetLogLevel::new(LogLevel::Info)).await.unwrap();

    client.execute(Set::mode(2, "720p5000")).await.unwrap();
    let channels = client.execute(Info).await.unwrap();
    assert_eq!(channels[1].format, "720p5000");
    client.execute(Set::mode(2, "720p2500")).await.unwrap();
    assert_eq!(client.execute(Info).await.unwrap()[1].format, "720p2500");
    assert_eq!(code(client.execute(Set::mode(2, "no_such_format")).await), 403);
    // 2.5 has no other channel setting.
    assert_eq!(code(client.execute(Set::channel_layout(2, "stereo")).await), 403);

    // A lock keeps the other connections off the channel.
    let other = Client::new(options());
    other.wait_connected(Duration::from_secs(10)).await.unwrap();
    client.execute(Lock::acquire(2, "amcp client secret")).await.unwrap();
    assert_eq!(code(other.execute(Play::new(2, 10).clip(STILL)).await), 503);
    client.execute(Play::new(2, 10).clip(STILL)).await.unwrap();
    // With the same phrase the other connection shares the channel.
    other.execute(Lock::acquire(2, "amcp client secret")).await.unwrap();
    other.execute(Play::new(2, 11).clip(STILL)).await.unwrap();
    other.execute(Lock::release(2)).await.unwrap();
    assert_eq!(code(other.execute(Play::new(2, 12).clip(STILL)).await), 503);
    client.execute(Lock::release(2)).await.unwrap();
    other.execute(Play::new(2, 12).clip(STILL)).await.unwrap();

    // The test server has no clear phrase, so any phrase clears the locks.
    client.execute(Lock::acquire(2, "x")).await.unwrap();
    other.execute(Lock::clear(2, "anything")).await.unwrap();
    other.execute(Play::new(2, 13).clip(STILL)).await.unwrap();
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn swap_outputs_and_the_background() {
    let _guard = SERVER.lock().await;
    let client = connect().await;

    // Swap two layers, then two whole channels.
    client
        .execute(Play::new(1, 10).clip(CLIP_10S).looping(true))
        .await
        .unwrap();
    client.execute(Play::new(2, 20).clip(STILL)).await.unwrap();
    eventually(
        "both play",
        || async {
            (
                client.execute(InfoChannel::new(1)).await.unwrap(),
                client.execute(InfoChannel::new(2)).await.unwrap(),
            )
        },
        |(one, two)| one.layer(10).is_some() && two.layer(20).is_some(),
    )
    .await;
    client
        .execute(Swap::layers(1, 10, 2, 20).transforms(true))
        .await
        .unwrap();
    eventually(
        "the layers changed places",
        || async { client.execute(InfoLayer::new(2, 20)).await.unwrap() },
        |info| {
            info.layer(20)
                .is_some_and(|l| l.foreground.file_name().is_some_and(|name| name.contains(CLIP_10S)))
        },
    )
    .await;
    client.execute(Swap::channels(1, 2)).await.unwrap();
    eventually(
        "the channels changed places",
        || async { client.execute(InfoChannel::new(1)).await.unwrap() },
        |info| {
            info.layer(20)
                .is_some_and(|l| l.foreground.file_name().is_some_and(|name| name.contains(CLIP_10S)))
        },
    )
    .await;

    // An output is added with a number and removed by it.
    client
        .execute(
            Add::new(1, "FILE")
                .index(99)
                .arg("/casparcg/log/amcp client test.mp4")
                .arg("-codec:v")
                .arg("libx264"),
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    client.execute(Remove::index(1, 99)).await.unwrap();
    assert_eq!(code(client.execute(Remove::index(1, 99)).await), 404);
    // And by the same description it was added with.
    client
        .execute(Add::new(1, "FILE /casparcg/log/amcp-client-test-2.mp4"))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    client
        .execute(Remove::consumer(1, "FILE /casparcg/log/amcp-client-test-2.mp4"))
        .await
        .unwrap();

    // `PRINT` is accepted. The media folder of the test server is read-only,
    // so no image is expected.
    client.execute(Print::new(1).name("amcp client print")).await.unwrap();

    // `CALLBG` talks to the clip loaded in the background.
    client.execute(Loadbg::new(1, 60, CLIP_10S)).await.unwrap();
    let answer = client.execute(Callbg::new(1, 60, "SEEK").arg(50)).await.unwrap();
    assert_eq!(answer.as_deref(), Some("50"));

    client.execute(ClearAll).await.unwrap();
    for channel in [1, 2] {
        eventually(
            "every channel is empty",
            || async { client.execute(InfoChannel::new(channel)).await.unwrap() },
            |info| info.layers.is_empty(),
        )
        .await;
    }
}

#[tokio::test]
#[ignore = "needs a real CasparCG"]
async fn bye_kill_and_restart() {
    let _guard = SERVER.lock().await;
    let client = connect().await;

    // `BYE`: CasparCG closes without answering, and the client connects again.
    assert_eq!(client.execute(Bye).await, Err(Error::Disconnected));
    client.wait_connected(Duration::from_secs(10)).await.unwrap();
    client.execute(Info).await.unwrap();

    // `RESTART` and `KILL` shut the server down. The test container starts it
    // again either way, and the client comes back by itself.
    for round in 0..2 {
        client.execute(Play::new(1, 10).clip(STILL)).await.unwrap();
        let mut state = client.watch_state();
        let result = if round == 0 {
            client.execute(Restart).await
        } else {
            client.execute(Kill).await
        };
        // The answer may or may not get out before the server goes down.
        assert!(matches!(result, Ok(()) | Err(Error::Disconnected)), "{result:?}");
        tokio::time::timeout(Duration::from_secs(20), async {
            while client.is_connected() {
                state.changed().await.unwrap();
            }
        })
        .await
        .expect("the server did not go down");
        client
            .wait_connected(Duration::from_secs(60))
            .await
            .expect("the server did not come back");
        // A new server: nothing is left of what was playing.
        let info = client.execute(InfoChannel::new(1)).await.unwrap();
        assert!(info.layers.is_empty());
    }
}
