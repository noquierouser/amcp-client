//! El receptor OSC contra un emisor simulado, por la red local del equipo.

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
async fn recibe_un_lote_y_dice_quien_lo_mando() {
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
async fn un_datagrama_invalido_no_bota_el_receptor() {
    let (mut receiver, sender) = pair().await;
    sender.send(b"esto no es OSC").await.unwrap();
    sender
        .send(&encode::message(&msg("/ok", vec![OscValue::Bool(true)])))
        .await
        .unwrap();

    match receiver.recv().await {
        Err(ReceiveError::Malformed { from, .. }) => assert_eq!(from, sender.local_addr().unwrap()),
        other => panic!("se esperaba un datagrama inválido, llegó {other:?}"),
    }
    let received = receiver.recv().await.unwrap();
    assert_eq!(received.packet.messages, vec![msg("/ok", vec![OscValue::Bool(true)])]);
}

#[tokio::test]
async fn recibe_un_datagrama_grande() {
    // Un solo mensaje bastante mayor que los 2 KiB con que CasparCG corta sus paquetes.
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
async fn receptor_y_estado_juntos_siguen_una_reproduccion() {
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
            // El primer cuadro sin la capa todavía la conserva.
            40 => assert!(!foreground.is_empty()),
            _ => assert!(foreground.is_empty(), "la capa sigue en el cuadro {frame}"),
        }
    }
}

#[tokio::test]
async fn recv_se_puede_cancelar_sin_perder_paquetes() {
    let (mut receiver, sender) = pair().await;
    assert!(
        tokio::time::timeout(Duration::from_millis(50), receiver.recv())
            .await
            .is_err()
    );
    sender.send(&encode::message(&msg("/uno", vec![]))).await.unwrap();
    sender.send(&encode::message(&msg("/dos", vec![]))).await.unwrap();
    assert_eq!(receiver.recv().await.unwrap().packet.messages[0].address, "/uno");
    assert_eq!(receiver.recv().await.unwrap().packet.messages[0].address, "/dos");
}
