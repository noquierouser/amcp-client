//! Client tests against the simulated AMCP server.
//!
//! They cover the connection base: matching responses, timeouts,
//! reconnection and the `PING` watchdog. They use short times and the real clock.

use std::time::{Duration, Instant};

use amcp_client::command::{
    Bye, Call, CgAdd, CgInvoke, Cinf, ClipType, Cls, Custom, DataList, DataRetrieve, Fill, GetLogLevel, GetVersion,
    Info, InfoChannel, InfoConfig, InfoPaths, InfoSystem, Loadbg, LogLevel, MixerCommit, MixerFill, MixerMipmap,
    MixerOpacity, Play, Stop, Tls,
};
use amcp_client::mock::{MockServer, Reply};
use amcp_client::{Batch, Client, ConnectionState, DisconnectReason, Error, Event, Options, Version};
use tokio::sync::broadcast;

const MS: Duration = Duration::from_millis(1);
const WAIT: Duration = Duration::from_secs(5);

fn options(port: u16) -> Options {
    Options {
        host: "127.0.0.1".into(),
        port,
        auto_connect: true,
        request_timeout: 300 * MS,
        ping_interval: Some(100 * MS),
        reconnect_delay: 50 * MS,
        connect_timeout: 300 * MS,
        version: None,
        osc_subscribe: None,
    }
}

async fn connected(server: &MockServer) -> Client {
    let client = Client::new(options(server.port()));
    client.wait_connected(WAIT).await.expect("did not connect");
    client
}

async fn wait_for(what: &str, mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < WAIT, "did not happen in time: {what}");
        tokio::time::sleep(5 * MS).await;
    }
}

async fn next_event(events: &mut broadcast::Receiver<Event>, what: &str, wanted: impl Fn(&Event) -> bool) -> Event {
    let search = async {
        loop {
            let event = events.recv().await.expect("the event channel was closed");
            if wanted(&event) {
                return event;
            }
        }
    };
    tokio::time::timeout(WAIT, search)
        .await
        .unwrap_or_else(|_| panic!("the event did not arrive: {what}"))
}

/// The commands the server received, without the handshake `VERSION`s.
fn commands(server: &MockServer) -> Vec<String> {
    server.received().into_iter().filter(|c| c != "VERSION").collect()
}

#[tokio::test]
async fn connects_and_detects_the_version() {
    let server = MockServer::start().await;
    let client = Client::new(options(server.port()));
    let mut events = client.events();

    let info = client.wait_connected(WAIT).await.unwrap();
    assert_eq!(info.version, Version::V23);
    assert_eq!(info.full_version, "2.5.1 N/A Stable");
    assert!(info.detected);
    assert!(client.is_connected());
    assert_eq!(client.server_version(), Some(info.clone()));
    assert_eq!(
        next_event(&mut events, "conectado", |e| matches!(e, Event::Connected(_))).await,
        Event::Connected(info)
    );
    assert_eq!(server.received(), vec!["VERSION"]);
}

#[tokio::test]
async fn without_auto_connect_it_waits_for_connect() {
    let server = MockServer::start().await;
    let client = Client::new(Options {
        auto_connect: false,
        ..options(server.port())
    });
    tokio::time::sleep(100 * MS).await;
    assert_eq!(client.state(), ConnectionState::Disconnected);
    assert_eq!(server.total_connections(), 0);
    assert_eq!(client.execute(Play::new(1, 10)).await, Err(Error::NotConnected));

    client.connect();
    client.wait_connected(WAIT).await.unwrap();
}

#[tokio::test]
async fn sends_the_command_and_gets_the_response() {
    let server = MockServer::start().await;
    let client = connected(&server).await;

    client.execute(Play::new(1, 10).clip("AMB")).await.unwrap();
    client
        .execute(Loadbg::new(1, 10, "with space").auto(true))
        .await
        .unwrap();
    client.execute(Stop::new(1, 10)).await.unwrap();

    assert_eq!(
        commands(&server),
        vec![r#"PLAY 1-10 "AMB""#, r#"LOADBG 1-10 "with space" AUTO"#, "STOP 1-10"]
    );
}

#[tokio::test]
async fn returns_typed_data() {
    let server = MockServer::start().await;
    server.on("CALL", Reply::data("201 CALL OK", "50"));
    server.on(
        "CINF",
        Reply::data("201 CINF OK", r#""AMB"  MOVIE  1234 20230609070542 250 1/25"#),
    );
    server.on(
        "CLS",
        Reply::list(
            "200 CLS OK",
            &[
                r#""A B"  MOVIE  1 20230609070542 75 1/25"#,
                r#""C"  STILL  2 20230609070542 0 0/1"#,
            ],
        ),
    );
    let client = connected(&server).await;

    assert_eq!(
        client.execute(Call::new(1, 10, "SEEK").arg(50)).await.unwrap(),
        Some("50".to_owned())
    );
    let clip = client.execute(Cinf::new("AMB")).await.unwrap();
    assert_eq!(
        (clip.clip.as_str(), clip.frames, clip.frame_rate()),
        ("AMB", 250, Some(25.0))
    );
    let clips = client.execute(Cls::new()).await.unwrap();
    assert_eq!(
        clips.iter().map(|c| (c.clip.as_str(), c.kind)).collect::<Vec<_>>(),
        vec![("A B", ClipType::Movie), ("C", ClipType::Still)]
    );
    let channels = client.execute(Info).await.unwrap();
    assert_eq!(channels.len(), 2);
    let channel = client.execute(InfoChannel::new(1)).await.unwrap();
    assert_eq!(channel.frame_rate(), Some(25.0));
    let version = client.execute(GetVersion).await.unwrap();
    assert_eq!(version.full_version, "2.5.1 N/A Stable");
}

#[tokio::test]
async fn an_error_code_is_an_error() {
    let server = MockServer::start().await;
    server.on("PLAY", Reply::status("404 PLAY FAILED"));
    server.on("STOP", Reply::status("504 QUEUE OVERFLOW"));
    let client = connected(&server).await;

    let error = client.execute(Play::new(1, 10).clip("NOPE")).await.unwrap_err();
    let command = error.as_command().expect("should be a command error");
    assert_eq!(command.code(), 404);
    assert!(command.is_not_found());
    assert_eq!(command.command, r#"PLAY 1-10 "NOPE""#);
    assert_eq!(command.response.action(), Some("PLAY"));

    let error = client.execute(Stop::new(1, 10)).await.unwrap_err();
    assert!(error.as_command().unwrap().is_queue_overflow());

    // A command CasparCG does not understand: 400 with the command echoed as data.
    let error = client.execute(Custom::new("FOO BAR")).await.unwrap_err();
    let command = error.as_command().unwrap();
    assert_eq!(command.code(), 400);
    assert_eq!(command.response.data.len(), 1);
    assert!(command.response.data[0].ends_with("FOO BAR"));

    // The connection keeps working after the errors.
    client.execute(Loadbg::new(1, 10, "AMB")).await.unwrap();
}

#[tokio::test]
async fn data_that_cannot_be_understood_is_a_parse_error() {
    let server = MockServer::start().await;
    server.on("INFO 1", Reply::data("201 INFO OK", "esto no es xml"));
    let client = connected(&server).await;
    assert!(matches!(
        client.execute(InfoChannel::new(1)).await,
        Err(Error::Parse { .. })
    ));
}

#[tokio::test]
async fn matches_responses_that_arrive_out_of_order() {
    let server = MockServer::start().await;
    server.on("CALL 1-10 A", Reply::data("201 CALL OK", "primera").after(120 * MS));
    server.on("CALL 1-10 B", Reply::data("201 CALL OK", "segunda").after(60 * MS));
    server.on("CALL 1-10 C", Reply::data("201 CALL OK", "tercera"));
    let client = connected(&server).await;

    let a = client.send(Call::new(1, 10, "A")).await.unwrap();
    let b = client.send(Call::new(1, 10, "B")).await.unwrap();
    let c = client.send(Call::new(1, 10, "C")).await.unwrap();
    assert_eq!(a.line(), "CALL 1-10 A");

    assert_eq!(c.response().await.unwrap().data.as_deref(), Some("tercera"));
    assert_eq!(a.response().await.unwrap().data.as_deref(), Some("primera"));
    assert_eq!(b.response().await.unwrap().data.as_deref(), Some("segunda"));
}

#[tokio::test]
async fn many_commands_at_once_from_several_clones() {
    let server = MockServer::start().await;
    let client = connected(&server).await;

    let mut tasks = Vec::new();
    for n in 0..200u32 {
        let client = client.clone();
        tasks.push(tokio::spawn(async move {
            let raw = client
                .execute(Custom::new(format!("CALL 1-10 ECHO {n}")))
                .await
                .unwrap();
            assert_eq!(raw.text, "CALL OK");
        }));
    }
    for task in tasks {
        task.await.unwrap();
    }
    assert_eq!(commands(&server).len(), 200);
}

#[tokio::test]
async fn reads_fragmented_responses() {
    let server = MockServer::start().await;
    let lines: Vec<String> = (0..5)
        .map(|n| format!(r#""FOLDER/CLIP ÑANDÚ {n}"  MOVIE  {n} 20230609070542 250 1/25"#))
        .collect();
    server.on("CLS", Reply::list("200 CLS OK", &lines));
    let client = connected(&server).await;
    // 3-byte chunks: they cut lines, line endings and multi-byte characters.
    server.set_chunk_size(3);

    let clips = client.execute(Cls::new()).await.unwrap();
    assert_eq!(clips.len(), 5);
    assert_eq!(clips[4].clip, "FOLDER/CLIP ÑANDÚ 4");
    client.execute(Play::new(1, 10).clip("AMB")).await.unwrap();
}

#[tokio::test]
async fn with_no_response_it_times_out_and_the_late_one_is_reported() {
    let server = MockServer::start().await;
    server.on("PLAY", Reply::status("202 PLAY OK").after(450 * MS));
    let client = connected(&server).await;
    let mut events = client.events();

    let start = Instant::now();
    assert_eq!(
        client.execute(Play::new(1, 10).clip("LENTO")).await,
        Err(Error::Timeout)
    );
    let waited = start.elapsed();
    assert!(waited >= 280 * MS && waited < 440 * MS, "waited {waited:?}");

    // The response still arrives, late, and is handed to nobody.
    let event = next_event(&mut events, "unmatched response", |e| matches!(e, Event::Unmatched(_))).await;
    let Event::Unmatched(response) = event else {
        unreachable!()
    };
    assert_eq!(response.text, "PLAY OK");

    // A timeout does not drop the connection.
    assert!(client.is_connected());
    client.execute(Stop::new(1, 10)).await.unwrap();
}

#[tokio::test]
async fn without_a_server_commands_fail_immediately() {
    let port = MockServer::start().await.stop().await;
    let client = Client::new(options(port));
    let mut events = client.events();

    next_event(&mut events, "connection failure", |e| {
        matches!(e, Event::ConnectFailed(_))
    })
    .await;
    assert_eq!(client.state(), ConnectionState::Connecting);
    let start = Instant::now();
    assert_eq!(
        client.execute(Play::new(1, 10).clip("AMB")).await,
        Err(Error::NotConnected)
    );
    assert_eq!(client.ping().await, Err(Error::NotConnected));
    assert!(start.elapsed() < 100 * MS);
    assert_eq!(client.wait_connected(100 * MS).await, Err(Error::Timeout));
}

#[tokio::test]
async fn a_command_with_a_line_break_is_not_sent() {
    let server = MockServer::start().await;
    let client = connected(&server).await;
    assert!(matches!(
        client.execute(Custom::new("PLAY 1-10 A\r\nCLEAR 1")).await,
        Err(Error::InvalidCommand(_))
    ));
    assert!(matches!(
        client.execute(Custom::new("  ")).await,
        Err(Error::InvalidCommand(_))
    ));
    // Inside a quoted text, the break is escaped and the command does go out on one line.
    client.execute(Play::new(1, 10).clip("two\nlines")).await.unwrap();
    assert_eq!(commands(&server), vec![r#"PLAY 1-10 "two\nlines""#]);
}

#[tokio::test]
async fn if_the_connection_drops_pending_commands_fail_and_it_reconnects() {
    let server = MockServer::start().await;
    server.on("PLAY", Reply::none());
    let client = connected(&server).await;
    let mut events = client.events();

    let pending = client.send(Play::new(1, 10).clip("AMB")).await.unwrap();
    wait_for("the PLAY arrives", || commands(&server).len() == 1).await;
    server.disconnect_clients();

    assert_eq!(pending.response().await.unwrap_err(), Error::Disconnected);
    assert_eq!(
        next_event(&mut events, "desconectado", |e| matches!(e, Event::Disconnected(_))).await,
        Event::Disconnected(DisconnectReason::ClosedByServer)
    );
    next_event(&mut events, "reconectado", |e| matches!(e, Event::Connected(_))).await;
    assert_eq!(server.total_connections(), 2);

    // On reconnecting no earlier command is repeated.
    assert_eq!(commands(&server), vec![r#"PLAY 1-10 "AMB""#]);
    client.execute(Stop::new(1, 10)).await.unwrap();
}

#[tokio::test]
async fn a_drop_in_the_middle_of_a_response_does_not_taint_the_next() {
    let server = MockServer::start().await;
    server.on("CLS", Reply::none());
    let client = connected(&server).await;
    let mut events = client.events();

    let pending = client.send(Cls::new()).await.unwrap();
    wait_for("the CLS arrives", || commands(&server).len() == 1).await;
    // Half a list response, without its end, and then the drop.
    server.push("RES ffff 200 CLS OK\r\n\"A\"  MOVIE  1 20230609070542 75 1/25\r\n\"B");
    tokio::time::sleep(30 * MS).await;
    server.disconnect_clients();
    assert_eq!(pending.response().await.unwrap_err(), Error::Disconnected);

    next_event(&mut events, "reconectado", |e| matches!(e, Event::Connected(_))).await;
    server.on(
        "CLS",
        Reply::list("200 CLS OK", &[r#""C"  MOVIE  1 20230609070542 75 1/25"#]),
    );
    let clips = client.execute(Cls::new()).await.unwrap();
    assert_eq!(clips.iter().map(|c| c.clip.as_str()).collect::<Vec<_>>(), vec!["C"]);
}

#[tokio::test]
async fn reconnects_when_the_server_comes_back() {
    let server = MockServer::start().await;
    let client = connected(&server).await;
    let mut events = client.events();

    let port = server.stop().await;
    next_event(&mut events, "desconectado", |e| matches!(e, Event::Disconnected(_))).await;
    next_event(&mut events, "retry failure", |e| matches!(e, Event::ConnectFailed(_))).await;
    assert_eq!(client.execute(Play::new(1, 10)).await, Err(Error::NotConnected));
    assert_eq!(client.state(), ConnectionState::Connecting);

    let server = MockServer::start_on(port).await.unwrap();
    next_event(&mut events, "reconectado", |e| matches!(e, Event::Connected(_))).await;
    client.execute(Play::new(1, 10).clip("AMB")).await.unwrap();
    assert_eq!(commands(&server), vec![r#"PLAY 1-10 "AMB""#]);
}

#[tokio::test]
async fn if_ping_goes_unanswered_it_is_considered_down_and_reconnects() {
    let server = MockServer::start().await;
    let client = connected(&server).await;
    let mut events = client.events();

    // The server hangs: the connection stays open, but it does not answer PING.
    server.set_answer_ping(false);
    let start = Instant::now();
    assert_eq!(
        next_event(&mut events, "PING timeout", |e| matches!(e, Event::Disconnected(_))).await,
        Event::Disconnected(DisconnectReason::PingTimeout)
    );
    let detected = start.elapsed();
    // 100 ms interval: detected between 2 and 3 intervals after it stops answering.
    assert!(detected >= 190 * MS && detected < 450 * MS, "detected in {detected:?}");
    assert!(!client.is_connected());
    assert_eq!(client.execute(Play::new(1, 10)).await, Err(Error::NotConnected));

    // While PING goes unanswered, retries are not accepted as good.
    next_event(&mut events, "failed retry", |e| matches!(e, Event::ConnectFailed(_))).await;
    assert!(!client.is_connected());

    server.set_answer_ping(true);
    next_event(&mut events, "reconectado", |e| matches!(e, Event::Connected(_))).await;
    client.execute(Play::new(1, 10).clip("AMB")).await.unwrap();
}

#[tokio::test]
async fn the_idle_connection_is_kept_alive_with_ping() {
    let server = MockServer::start().await;
    let client = connected(&server).await;
    let mut events = client.events();
    tokio::time::sleep(600 * MS).await;
    assert!(client.is_connected());
    assert_eq!(server.total_connections(), 1);
    assert!(events.try_recv().is_err(), "there should be no events");
}

#[tokio::test]
async fn without_the_watchdog_it_connects_without_sending_ping() {
    let server = MockServer::start().await;
    server.set_answer_ping(false);
    let client = Client::new(Options {
        ping_interval: None,
        ..options(server.port())
    });
    client.wait_connected(WAIT).await.unwrap();
    tokio::time::sleep(300 * MS).await;
    assert!(client.is_connected());
    client.execute(Play::new(1, 10).clip("AMB")).await.unwrap();
}

#[tokio::test]
async fn ping_measures_the_response() {
    let server = MockServer::start().await;
    let client = connected(&server).await;
    let elapsed = client.ping().await.unwrap();
    assert!(elapsed < 200 * MS);

    let client = Client::new(Options {
        ping_interval: None,
        ..options(server.port())
    });
    client.wait_connected(WAIT).await.unwrap();
    server.set_answer_ping(false);
    assert_eq!(client.ping().await, Err(Error::Timeout));
}

#[tokio::test]
async fn disconnect_closes_and_does_not_retry() {
    let server = MockServer::start().await;
    server.on("PLAY", Reply::none());
    let client = connected(&server).await;
    let mut events = client.events();

    let pending = client.send(Play::new(1, 10).clip("AMB")).await.unwrap();
    client.disconnect();
    assert_eq!(pending.response().await.unwrap_err(), Error::Disconnected);
    assert_eq!(
        next_event(&mut events, "desconectado", |e| matches!(e, Event::Disconnected(_))).await,
        Event::Disconnected(DisconnectReason::Requested)
    );
    wait_for("the server sees the close", || server.connection_count() == 0).await;

    tokio::time::sleep(250 * MS).await;
    assert_eq!(client.state(), ConnectionState::Disconnected);
    assert_eq!(server.total_connections(), 1, "it should not retry");
    assert_eq!(client.execute(Stop::new(1, 10)).await, Err(Error::NotConnected));

    client.connect();
    client.wait_connected(WAIT).await.unwrap();
    assert_eq!(server.total_connections(), 2);
}

#[tokio::test]
async fn connect_to_switches_servers() {
    let first = MockServer::start().await;
    let second = MockServer::start().await;
    second.set_version("2.3.0 N/A Stable");
    let client = connected(&first).await;

    client.connect_to("127.0.0.1", second.port());
    wait_for("connects to the second", || {
        client
            .server_version()
            .is_some_and(|v| v.full_version == "2.3.0 N/A Stable")
    })
    .await;
    wait_for("drops the first", || first.connection_count() == 0).await;
    client.execute(Play::new(1, 10).clip("AMB")).await.unwrap();
    assert!(commands(&first).is_empty());
    assert_eq!(commands(&second).len(), 1);
}

#[tokio::test]
async fn dropping_the_client_closes_the_connection() {
    let server = MockServer::start().await;
    let client = connected(&server).await;
    let clone = client.clone();
    drop(client);
    tokio::time::sleep(50 * MS).await;
    assert_eq!(server.connection_count(), 1, "one clone is still alive");
    drop(clone);
    wait_for("the connection closes", || server.connection_count() == 0).await;
}

#[tokio::test]
async fn with_casparcg_2_1_it_builds_commands_the_old_way() {
    let server = MockServer::start().await;
    server.set_version("2.1.0.f207a33 STABLE");
    let client = connected(&server).await;
    assert_eq!(client.server_version().unwrap().version, Version::V21);

    client
        .execute(Play::new(1, 10).clip("AMB").v_filter("yadif"))
        .await
        .unwrap();
    assert_eq!(commands(&server), vec![r#"PLAY 1-10 "AMB" FILTER yadif"#]);
}

#[tokio::test]
async fn the_version_can_be_forced() {
    let server = MockServer::start().await;
    let client = Client::new(Options {
        version: Some(Version::V21),
        ..options(server.port())
    });
    let info = client.wait_connected(WAIT).await.unwrap();
    assert_eq!(
        (info.version, info.full_version.as_str()),
        (Version::V21, "2.5.1 N/A Stable")
    );
    client
        .execute(Play::new(1, 10).clip("AMB").v_filter("yadif"))
        .await
        .unwrap();
    assert_eq!(commands(&server), vec![r#"PLAY 1-10 "AMB" FILTER yadif"#]);
}

#[tokio::test]
async fn unsupported_version_connects_with_the_default_family_and_warns() {
    let server = MockServer::start().await;
    server.set_version("2.0.7.e9fc25a Stable");
    let client = Client::new(options(server.port()));
    let mut events = client.events();
    next_event(&mut events, "warning", |e| matches!(e, Event::Warning(_))).await;
    let info = client.wait_connected(WAIT).await.unwrap();
    assert_eq!((info.version, info.detected), (Version::V23, false));
}

#[tokio::test]
async fn if_version_goes_unanswered_it_connects_anyway_and_warns() {
    let server = MockServer::start().await;
    server.on("VERSION", Reply::none());
    let client = Client::new(options(server.port()));
    let mut events = client.events();
    next_event(&mut events, "warning", |e| matches!(e, Event::Warning(_))).await;
    let info = client.wait_connected(WAIT).await.unwrap();
    assert_eq!(
        (info.version, info.detected, info.full_version.as_str()),
        (Version::V23, false, "")
    );
    client.execute(Play::new(1, 10).clip("AMB")).await.unwrap();
}

#[tokio::test]
async fn an_unknown_line_is_reported_and_breaks_nothing() {
    let server = MockServer::start().await;
    let client = connected(&server).await;
    let mut events = client.events();
    server.push("this is not AMCP\r\n202 PLAY OK\r\n");
    assert_eq!(
        next_event(&mut events, "unknown line", |e| matches!(e, Event::Unrecognized(_))).await,
        Event::Unrecognized("this is not AMCP".into())
    );
    // A response without an identifier has no owner either.
    next_event(&mut events, "unmatched response", |e| matches!(e, Event::Unmatched(_))).await;
    client.execute(Play::new(1, 10).clip("AMB")).await.unwrap();
}

#[tokio::test]
async fn by_default_it_does_not_subscribe_to_osc() {
    let server = MockServer::start().await;
    let client = connected(&server).await;
    client.execute(Play::new(1, 10).clip("AMB")).await.unwrap();
    assert!(server.received().iter().all(|c| !c.starts_with("OSC")));
}

#[tokio::test]
async fn with_the_option_it_subscribes_to_osc_before_reporting_ready() {
    let server = MockServer::start().await;
    // The answer is slow: the connection must not be ready before it arrives.
    server.on("OSC SUBSCRIBE", Reply::status("202 OSC SUBSCRIBE OK").after(150 * MS));
    let client = Client::new(Options {
        osc_subscribe: Some(6250),
        ..options(server.port())
    });
    wait_for("the subscription is sent", || {
        server.received().contains(&"OSC SUBSCRIBE 6250".to_owned())
    })
    .await;
    assert!(!client.is_connected(), "ready before the subscription was answered");
    assert!(matches!(
        client.execute(Play::new(1, 10).clip("AMB")).await,
        Err(Error::NotConnected)
    ));

    client.wait_connected(WAIT).await.unwrap();
    assert_eq!(server.received(), vec!["VERSION", "OSC SUBSCRIBE 6250"]);
    client.execute(Play::new(1, 10).clip("AMB")).await.unwrap();
}

#[tokio::test]
async fn with_the_option_it_subscribes_again_after_every_reconnection() {
    let server = MockServer::start().await;
    let client = Client::new(Options {
        osc_subscribe: Some(6251),
        ..options(server.port())
    });
    let mut events = client.events();
    client.wait_connected(WAIT).await.unwrap();
    let subscriptions = |server: &MockServer| server.received().iter().filter(|c| *c == "OSC SUBSCRIBE 6251").count();
    assert_eq!(subscriptions(&server), 1);

    for round in 2..=3 {
        server.disconnect_clients();
        next_event(&mut events, "disconnected", |e| matches!(e, Event::Disconnected(_))).await;
        next_event(&mut events, "connected again", |e| matches!(e, Event::Connected(_))).await;
        // By the time `Connected` is reported, the subscription is already in place.
        assert_eq!(subscriptions(&server), round);
    }
    assert!(events.try_recv().is_err(), "a clean resubscription emits no warning");
}

#[tokio::test]
async fn a_refused_osc_subscription_warns_and_still_connects() {
    let server = MockServer::start().await;
    server.on("OSC SUBSCRIBE", Reply::status("403 OSC SUBSCRIBE BAD PORT"));
    let client = Client::new(Options {
        osc_subscribe: Some(1),
        ..options(server.port())
    });
    let mut events = client.events();
    let warning = next_event(&mut events, "warning", |e| matches!(e, Event::Warning(_))).await;
    assert_eq!(
        warning,
        Event::Warning("CasparCG refused the OSC subscription: 403 OSC SUBSCRIBE BAD PORT".into())
    );
    client.wait_connected(WAIT).await.unwrap();
    client.execute(Play::new(1, 10).clip("AMB")).await.unwrap();
}

#[tokio::test]
async fn an_unanswered_osc_subscription_warns_and_still_connects() {
    let server = MockServer::start().await;
    server.on("OSC SUBSCRIBE", Reply::none());
    let client = Client::new(Options {
        osc_subscribe: Some(6250),
        ..options(server.port())
    });
    let mut events = client.events();
    let warning = next_event(&mut events, "warning", |e| matches!(e, Event::Warning(_))).await;
    assert_eq!(
        warning,
        Event::Warning("CasparCG did not answer OSC SUBSCRIBE in time".into())
    );
    let info = client.wait_connected(WAIT).await.unwrap();
    assert!(info.detected);
    client.execute(Play::new(1, 10).clip("AMB")).await.unwrap();
}

#[tokio::test]
async fn it_subscribes_to_osc_even_without_the_watchdog_or_a_version_answer() {
    let server = MockServer::start().await;
    server.on("VERSION", Reply::none());
    let client = Client::new(Options {
        osc_subscribe: Some(6250),
        ping_interval: None,
        ..options(server.port())
    });
    client.wait_connected(WAIT).await.unwrap();
    assert_eq!(server.received(), vec!["VERSION", "OSC SUBSCRIBE 6250"]);
}

// ---------------------------------------------------------------------------
// Batches

#[tokio::test]
async fn a_batch_goes_out_between_begin_and_commit() {
    let server = MockServer::start().await;
    server.on("CALL", Reply::data("201 CALL OK", "50"));
    let client = connected(&server).await;

    let mut batch = Batch::new();
    let play = batch.add(Play::new(1, 10).clip("AMB"));
    let fade = batch.add(MixerOpacity::new(1, 20, 0.0).duration(25));
    let call = batch.add(Call::new(1, 10, "SEEK").arg(50));
    assert_eq!(batch.len(), 3);
    assert_eq!(call.index(), 2);

    let result = client.execute_batch(batch).await.unwrap();
    assert_eq!(
        commands(&server),
        vec![
            "BEGIN",
            r#"PLAY 1-10 "AMB""#,
            "MIXER 1-20 OPACITY 0 25",
            "CALL 1-10 SEEK 50",
            "COMMIT"
        ]
    );
    result.ok().unwrap();
    assert_eq!(result.len(), 3);
    assert!(!result.is_partial());
    assert_eq!(result.commit().map(|commit| commit.text.as_str()), Some("COMMIT OK"));
    result.get(&play).unwrap();
    result.get(&fade).unwrap();
    assert_eq!(result.get(&call).unwrap(), Some("50".to_owned()));
}

#[tokio::test]
async fn a_batch_reports_the_command_that_failed() {
    let server = MockServer::start().await;
    server.on("PLAY 1-10 \"MISSING\"", Reply::status("404 PLAY FAILED"));
    let client = connected(&server).await;

    let mut batch = Batch::new();
    let good = batch.add(Play::new(1, 20).clip("AMB"));
    let bad = batch.add(Play::new(1, 10).clip("MISSING"));
    let result = client.execute_batch(batch).await.unwrap();

    assert!(result.is_partial());
    result.get(&good).unwrap();
    match result.get(&bad) {
        Err(Error::Command(error)) => {
            assert!(error.is_not_found());
            assert_eq!(error.command, r#"PLAY 1-10 "MISSING""#);
        }
        other => panic!("expected a 404 and got {other:?}"),
    }
    assert!(matches!(result.ok(), Err(Error::Command(_))));
}

#[tokio::test]
async fn a_batch_does_not_wait_for_a_commit_that_will_not_come() {
    let server = MockServer::start().await;
    let client = connected(&server).await;

    // CasparCG refuses the second command on arrival, so the batch is left
    // with one command and `COMMIT` is not answered.
    let mut batch = Batch::new();
    batch.add(Play::new(1, 10).clip("AMB"));
    batch.add(Custom::new("NOT_A_COMMAND"));
    let started = Instant::now();
    let result = client.execute_batch(batch).await.unwrap();

    assert!(started.elapsed() < 200 * MS, "it waited for the COMMIT response");
    assert!(result.commit().is_none());
    assert!(matches!(result.response(0), Some(Ok(raw)) if raw.code == 202));
    assert!(matches!(result.response(1), Some(Ok(raw)) if raw.code == 400));
    assert!(result.ok().is_err());

    // The late timeout of the unanswered `COMMIT` disturbs nothing.
    tokio::time::sleep(400 * MS).await;
    client.execute(Play::new(1, 10)).await.unwrap();
}

#[tokio::test]
async fn a_batch_of_one_command_goes_out_alone_and_an_empty_one_sends_nothing() {
    let server = MockServer::start().await;
    let client = connected(&server).await;

    let result = client.execute_batch(Batch::new()).await.unwrap();
    assert!(result.is_empty());
    assert!(commands(&server).is_empty());

    let mut batch = Batch::new();
    let play = batch.add(Play::new(1, 10).clip("AMB"));
    let result = client.execute_batch(batch).await.unwrap();
    result.get(&play).unwrap();
    assert!(result.commit().is_none());
    assert_eq!(commands(&server), vec![r#"PLAY 1-10 "AMB""#]);
}

#[tokio::test]
async fn a_batch_refused_whole_is_an_error() {
    let server = MockServer::start().await;
    server.on("COMMIT", Reply::status("504 QUEUE OVERFLOW"));
    let client = connected(&server).await;

    let mut batch = Batch::new();
    batch.add(Play::new(1, 10).clip("A"));
    batch.add(Play::new(1, 20).clip("B"));
    match client.execute_batch(batch).await {
        Err(Error::Command(error)) => assert!(error.is_queue_overflow()),
        other => panic!("expected a 504 and got {other:?}"),
    }
}

#[tokio::test]
async fn a_batch_is_not_sent_without_a_connection_or_with_a_bad_command() {
    let server = MockServer::start().await;
    let client = connected(&server).await;

    let mut batch = Batch::new();
    batch.add(Play::new(1, 10).clip("A"));
    batch.add(Custom::new("PLAY 1-10 \r\nKILL"));
    assert!(matches!(
        client.execute_batch(batch).await,
        Err(Error::InvalidCommand(_))
    ));
    assert!(commands(&server).is_empty());

    client.disconnect();
    wait_for("disconnected", || !client.is_connected()).await;
    let mut batch = Batch::new();
    batch.add(Play::new(1, 10).clip("A"));
    batch.add(Play::new(1, 20).clip("B"));
    assert_eq!(client.execute_batch(batch).await, Err(Error::NotConnected));
}

// ---------------------------------------------------------------------------
// The rest of the commands, end to end

#[tokio::test]
async fn mixer_changes_and_queries() {
    let server = MockServer::start().await;
    server.on("MIXER 1-10 OPACITY", Reply::data("201 MIXER OK", "0.500000"));
    server.on("MIXER 1-10 OPACITY 0.5", Reply::status("202 MIXER OK"));
    server.on(
        "MIXER 1-10 FILL",
        Reply::data("201 MIXER OK", "0.000000 0.000000 1.000000 1.000000"),
    );
    let client = connected(&server).await;

    client.execute(MixerOpacity::new(1, 10, 0.5)).await.unwrap();
    assert_eq!(client.execute(MixerOpacity::get(1, 10)).await.unwrap(), 0.5);
    assert_eq!(
        client.execute(MixerFill::get(1, 10)).await.unwrap(),
        Fill::new(0.0, 0.0, 1.0, 1.0)
    );
    client.execute(MixerCommit::new(1)).await.unwrap();
    assert_eq!(
        commands(&server),
        vec![
            "MIXER 1-10 OPACITY 0.5",
            "MIXER 1-10 OPACITY",
            "MIXER 1-10 FILL",
            "MIXER 1 COMMIT"
        ]
    );
}

#[tokio::test]
async fn templates_data_and_configuration() {
    let server = MockServer::start().await;
    server.on("CG 1-20 INVOKE", Reply::data("201 CG OK", "done"));
    server.on("DATA RETRIEVE", Reply::data("201 DATA RETRIEVE OK", "{\"a\":1}"));
    server.on("DATA LIST", Reply::list("200 DATA LIST OK", &["ONE", "SUB/TWO"]));
    server.on("TLS", Reply::list("200 TLS OK", &["LOWER-THIRD", "SCOREBUG"]));
    let client = connected(&server).await;

    client
        .execute(
            CgAdd::new(1, 20, "lower-third")
                .play_on_load(true)
                .data(r#"{"name":"Ana"}"#),
        )
        .await
        .unwrap();
    assert_eq!(client.execute(CgInvoke::new(1, 20, "reset()")).await.unwrap(), "done");
    assert_eq!(client.execute(DataRetrieve::new("x")).await.unwrap(), "{\"a\":1}");
    assert_eq!(client.execute(DataList::new()).await.unwrap(), vec!["ONE", "SUB/TWO"]);
    assert_eq!(
        client.execute(Tls::new()).await.unwrap(),
        vec!["LOWER-THIRD", "SCOREBUG"]
    );
    assert_eq!(client.execute(GetLogLevel).await.unwrap(), LogLevel::Info);

    let config = client.execute(InfoConfig).await.unwrap();
    assert_eq!(config.channels.len(), 2);
    assert_eq!(config.controllers, vec![(5250, "AMCP".to_owned())]);
    let paths = client.execute(InfoPaths).await.unwrap();
    assert_eq!(paths.media.as_deref(), Some("media/"));

    assert_eq!(
        commands(&server)[0],
        r#"CG 1-20 ADD 1 "lower-third" 1 "{\"name\":\"Ana\"}""#
    );
}

#[tokio::test]
async fn a_command_the_server_does_not_have_is_a_command_error() {
    let server = MockServer::start().await;
    let client = connected(&server).await;

    // CasparCG 2.5 answers 400 to the commands only older versions have.
    match client.execute(MixerMipmap::new(1, 10, true)).await {
        Err(Error::Command(error)) => assert_eq!(error.code(), 400),
        other => panic!("expected a 400 and got {other:?}"),
    }
    // The old `INFO` variants are answered as a plain `INFO`.
    assert!(client.execute(InfoSystem).await.unwrap().contains("720p2500"));
}

#[tokio::test]
async fn bye_ends_with_the_connection_closed_and_the_client_comes_back() {
    let server = MockServer::start().await;
    let client = connected(&server).await;

    let pending = client.send(Bye).await.unwrap();
    server.disconnect_clients();
    assert_eq!(pending.response().await.map(|r| r.data), Err(Error::Disconnected));
    client.wait_connected(WAIT).await.unwrap();
    wait_for("second connection", || server.total_connections() == 2).await;
}

#[tokio::test]
async fn a_server_without_ping_is_used_without_the_watchdog() {
    // CasparCG 2.1 has no `PING`.
    let server = MockServer::start().await;
    server.set_knows_ping(false);
    server.set_version("2.1.0.f207a33 STABLE");
    let client = Client::new(Options {
        auto_connect: false,
        ping_interval: Some(Duration::from_millis(60)),
        ..options(server.port())
    });
    let mut events = client.events();
    client.connect();
    client.wait_connected(Duration::from_secs(2)).await.unwrap();
    next_event(
        &mut events,
        "the warning about PING",
        |event| matches!(event, Event::Warning(text) if text.contains("PING")),
    )
    .await;
    assert_eq!(client.server_version().unwrap().version, Version::V21);

    // Several watchdog periods later the connection is still up, and no more `PING` went out.
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(client.is_connected());
    assert_eq!(server.total_connections(), 1);
    assert_eq!(
        commands(&server).iter().filter(|line| line.starts_with("PING")).count(),
        1
    );
    client.execute(Play::new(1, 10).clip("AMB")).await.unwrap();

    // Asking for a ping by hand says the server does not have it.
    match client.ping().await {
        Err(Error::Command(error)) => assert_eq!(error.code(), 400),
        other => panic!("expected a 400 and got {other:?}"),
    }
}

#[tokio::test]
async fn a_batch_to_a_server_older_than_2_4_goes_as_plain_commands() {
    let server = MockServer::start().await;
    server.set_version("2.3.3 N/A Stable");
    server.on("PLAY 1-11", Reply::status("404 PLAY FAILED"));
    let client = connected(&server).await;
    server.clear_received();

    let mut batch = Batch::new();
    let first = batch.add(Play::new(1, 10).clip("AMB"));
    let missing = batch.add(Play::new(1, 11).clip("NOPE"));
    let last = batch.add(MixerOpacity::new(1, 10, 0.5));
    let result = client.execute_batch(batch).await.unwrap();

    assert!(result.commit().is_none());
    result.get(&first).unwrap();
    result.get(&last).unwrap();
    assert!(matches!(result.get(&missing), Err(Error::Command(error)) if error.code() == 404));
    assert!(result.ok().is_err());
    assert_eq!(
        commands(&server),
        vec![r#"PLAY 1-10 "AMB""#, r#"PLAY 1-11 "NOPE""#, "MIXER 1-10 OPACITY 0.5"]
    );
}
