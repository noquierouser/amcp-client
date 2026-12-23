//! The OSC receiver against a simulated sender, over the local loopback.

use std::time::Duration;

use amcp_client::osc::{OscMessage, OscReceiver, OscState, OscValue, ReceiveError, encode};
use tokio::net::UdpSocket;

fn msg(address: &str, args: Vec<OscValue>) -> OscMessage {
    OscMessage {
        address: address.to_owned(),
        args,
    }
}

async fn pair() -> (OscReceiver, UdpSocket) {
    let receiver = OscReceiver::bind("127.0.0.1:0").await.unwrap();
    let sender = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    sender.connect(receiver.local_addr().unwrap()).await.unwrap();
    (receiver, sender)
}

#[tokio::test]
async fn receives_a_bundle_and_tells_who_sent_it() {
    let (mut receiver, sender) = pair().await;
    assert_ne!(receiver.port().unwrap(), 0);
    let messages = vec![
        msg("/channel/1/format", vec![OscValue::String("720p2500".into())]),
        msg("/channel/1/framerate", vec![OscValue::Int(25), OscValue::Int(1)]),
    ];
    sender.send(&encode::bundle(77, &messages)).await.unwrap();

    let received = tokio::time::timeout(Duration::from_secs(2), receiver.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(received.from, sender.local_addr().unwrap());
    assert_eq!(received.packet.time_tag, Some(77));
    assert_eq!(received.packet.messages, messages);
}

#[tokio::test]
async fn an_invalid_datagram_does_not_bring_the_receiver_down() {
    let (mut receiver, sender) = pair().await;
    sender.send(b"this is not OSC").await.unwrap();
    sender
        .send(&encode::message(&msg("/ok", vec![OscValue::Bool(true)])))
        .await
        .unwrap();

    match receiver.recv().await {
        Err(ReceiveError::Malformed { from, .. }) => assert_eq!(from, sender.local_addr().unwrap()),
        other => panic!("expected an invalid datagram, got {other:?}"),
    }
    let received = receiver.recv().await.unwrap();
    assert_eq!(received.packet.messages, vec![msg("/ok", vec![OscValue::Bool(true)])]);
}

#[tokio::test]
async fn receives_a_large_datagram() {
    // A single message well above the 2 KiB at which CasparCG cuts its packets.
    let (mut receiver, sender) = pair().await;
    let long = "x".repeat(30_000);
    let message = msg(
        "/channel/1/stage/layer/10/foreground/file/path",
        vec![OscValue::String(long)],
    );
    sender
        .send(&encode::bundle(1, std::slice::from_ref(&message)))
        .await
        .unwrap();
    let received = receiver.recv().await.unwrap();
    assert_eq!(received.packet.messages, vec![message]);
}

#[tokio::test]
async fn receiver_and_state_together_follow_a_playback() {
    let (mut receiver, sender) = pair().await;
    let mut state = OscState::new();
    let prefix = "/channel/1/stage/layer/10/foreground";
    for frame in 0..50u64 {
        let position = frame as f32 / 25.0;
        let mut messages = vec![msg("/channel/1/format", vec![OscValue::String("720p2500".into())])];
        if frame < 40 {
            messages.push(msg(
                &format!("{prefix}/producer"),
                vec![OscValue::String("ffmpeg".into())],
            ));
            messages.push(msg(
                &format!("{prefix}/file/time"),
                vec![OscValue::Float(position), OscValue::Float(1.6)],
            ));
        }
        sender.send(&encode::bundle(frame * 2, &messages)).await.unwrap();
        let received = receiver.recv().await.unwrap();
        assert_eq!(state.apply(&received.packet), vec![1]);

        let foreground = state.channel(1).unwrap().layer(10).foreground();
        match frame {
            0..40 => assert_eq!(foreground.time().map(|t| t.0), Some(f64::from(position))),
            // The first frame without the layer still keeps it.
            40 => assert!(!foreground.is_empty()),
            _ => assert!(foreground.is_empty(), "the layer is still there at frame {frame}"),
        }
    }
}

#[tokio::test]
async fn recv_can_be_cancelled_without_losing_packets() {
    let (mut receiver, sender) = pair().await;
    assert!(
        tokio::time::timeout(Duration::from_millis(50), receiver.recv())
            .await
            .is_err()
    );
    sender.send(&encode::message(&msg("/one", vec![]))).await.unwrap();
    sender.send(&encode::message(&msg("/two", vec![]))).await.unwrap();
    assert_eq!(receiver.recv().await.unwrap().packet.messages[0].address, "/one");
    assert_eq!(receiver.recv().await.unwrap().packet.messages[0].address, "/two");
}
