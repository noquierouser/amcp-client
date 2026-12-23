//! Pruebas contra un CasparCG real.
//!
//! No corren con `cargo test`: están marcadas `#[ignore]` porque necesitan un
//! servidor. Para correrlas, levantar el de pruebas y pedirlas por nombre:
//!
//! ```text
//! tools/casparcg-test/casparcg-test.sh start
//! AMCP_TEST_HOST=127.0.0.1 AMCP_TEST_PORT=5251 cargo test --test real_casparcg -- --ignored
//! ```
//!
//! NUNCA apuntarlas al CasparCG que emite: reproducen, detienen y limpian los
//! canales 1 y 2. Esperan los medios que genera `casparcg-test.sh`.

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

/// Las pruebas comparten un servidor, así que corren de a una.
static SERVER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn connect() -> Client {
    let host = std::env::var("AMCP_TEST_HOST").expect("falta AMCP_TEST_HOST: estas pruebas necesitan un CasparCG real");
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
        .expect("no se pudo conectar al CasparCG de pruebas");
    client.execute(Clear::channel(1)).await.unwrap();
    client.execute(Clear::channel(2)).await.unwrap();
    client
}

/// Repite una consulta hasta que cumpla la condición, porque CasparCG tarda
/// algunos cuadros en reflejar un comando en `INFO`.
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
        assert!(start.elapsed() < Duration::from_secs(8), "no ocurrió a tiempo: {what}");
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
#[ignore = "necesita un CasparCG real"]
async fn conecta_y_reconoce_la_version() {
    let _guard = SERVER.lock().await;
    let client = connect().await;
    let info = client.server_version().unwrap();
    assert!(info.detected, "versión no reconocida: {}", info.full_version);
    assert_eq!(info.version, Version::V23);
    assert!(
        info.full_version.starts_with("2.5."),
        "estas pruebas son para 2.5 y respondió {}",
        info.full_version
    );
    assert_eq!(client.execute(GetVersion).await.unwrap(), info);
    let rtt = client.ping().await.unwrap();
    assert!(rtt < Duration::from_secs(1));
}

#[tokio::test]
#[ignore = "necesita un CasparCG real"]
async fn info_lista_los_canales() {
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
#[ignore = "necesita un CasparCG real"]
async fn cls_y_cinf_informan_los_medios() {
    let _guard = SERVER.lock().await;
    let client = connect().await;

    let clips = client.execute(Cls::new()).await.unwrap();
    let find = |name: &str| {
        clips
            .iter()
            .find(|c| c.clip == name)
            .unwrap_or_else(|| panic!("falta {name} en {clips:?}"))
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

    // Un nombre con espacios va entre comillas.
    let info = client.execute(Cinf::new(CLIP_3S)).await.unwrap();
    assert_eq!(&info, short);

    // Un medio que no existe responde 501 con CasparCG 2.5.1 y el escáner 1.4.0.
    let error = client.execute(Cinf::new("NO_EXISTE")).await.unwrap_err();
    assert_eq!(error.code(), Some(501), "{error}");
}

#[tokio::test]
#[ignore = "necesita un CasparCG real"]
async fn play_pause_resume_stop() {
    let _guard = SERVER.lock().await;
    let client = connect().await;

    client.execute(Play::new(1, 10).clip(CLIP_10S)).await.unwrap();
    let fg = eventually("el clip avanza", || foreground(&client, 1, 10), |fg| position(fg) > 0.2).await;
    assert_eq!(fg.producer(), Some("ffmpeg"));
    assert_eq!(fg.file_name(), Some(CLIP_10S));
    assert_eq!(fg.file_time().map(|(_, total)| total), Some(10.0));
    assert_eq!(fg.is_paused(), Some(false));
    assert_eq!(fg.is_looping(), Some(false));

    client.execute(Pause::new(1, 10)).await.unwrap();
    let paused = eventually(
        "queda en pausa",
        || foreground(&client, 1, 10),
        |fg| fg.is_paused() == Some(true),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    let still_paused = foreground(&client, 1, 10).await;
    assert!(
        (position(&still_paused) - position(&paused)).abs() < 0.1,
        "en pausa no debe avanzar"
    );

    client.execute(Resume::new(1, 10)).await.unwrap();
    let resumed = eventually(
        "vuelve a avanzar",
        || foreground(&client, 1, 10),
        |fg| position(fg) > position(&paused) + 0.2,
    )
    .await;
    assert_eq!(resumed.is_paused(), Some(false));

    client.execute(Stop::new(1, 10)).await.unwrap();
    eventually(
        "la capa queda vacía",
        || foreground(&client, 1, 10),
        ProducerInfo::is_empty,
    )
    .await;
}

#[tokio::test]
#[ignore = "necesita un CasparCG real"]
async fn play_con_seek_loop_y_nombre_con_espacios() {
    let _guard = SERVER.lock().await;
    let client = connect().await;

    // SEEK 150 en un clip de 25 cuadros por segundo: parte en el segundo 6.
    client
        .execute(Play::new(1, 10).clip(CLIP_10S).seek(150).looping(true))
        .await
        .unwrap();
    let fg = eventually(
        "parte adelantado",
        || foreground(&client, 1, 10),
        |fg| position(fg) > 0.0,
    )
    .await;
    assert!((6.0..9.0).contains(&position(&fg)), "posición {}", position(&fg));
    assert_eq!(fg.is_looping(), Some(true));

    client.execute(Play::new(1, 10).clip(CLIP_3S)).await.unwrap();
    eventually(
        "cambia al clip con espacios",
        || foreground(&client, 1, 10),
        |fg| fg.file_name() == Some(CLIP_3S),
    )
    .await;

    // CALL sobre el clip al aire: SEEK devuelve el cuadro pedido.
    client.execute(Play::new(1, 10).clip(CLIP_10S)).await.unwrap();
    eventually(
        "clip largo al aire",
        || foreground(&client, 1, 10),
        |fg| fg.file_name() == Some(CLIP_10S),
    )
    .await;
    assert_eq!(
        client.execute(Call::new(1, 10, "SEEK").arg(200)).await.unwrap(),
        Some("200".to_owned())
    );
    eventually(
        "salta al segundo 8",
        || foreground(&client, 1, 10),
        |fg| position(fg) >= 8.0,
    )
    .await;
}

#[tokio::test]
#[ignore = "necesita un CasparCG real"]
async fn loadbg_deja_en_espera_y_play_lo_pasa_al_aire() {
    let _guard = SERVER.lock().await;
    let client = connect().await;

    client.execute(Play::new(1, 10).clip(CLIP_10S)).await.unwrap();
    client.execute(Loadbg::new(1, 10, CLIP_3S)).await.unwrap();
    let bg = eventually("queda en espera", || background(&client, 1, 10), |bg| !bg.is_empty()).await;
    assert_eq!(bg.file_name(), Some(CLIP_3S));
    assert_eq!(foreground(&client, 1, 10).await.file_name(), Some(CLIP_10S));

    // PLAY sin clip pasa al aire lo que estaba en espera.
    client.execute(Play::new(1, 10)).await.unwrap();
    eventually(
        "pasa al aire",
        || foreground(&client, 1, 10),
        |fg| fg.file_name() == Some(CLIP_3S),
    )
    .await;
    eventually(
        "la espera queda vacía",
        || background(&client, 1, 10),
        ProducerInfo::is_empty,
    )
    .await;
}

#[tokio::test]
#[ignore = "necesita un CasparCG real"]
async fn loadbg_auto_encadena_al_terminar_el_clip() {
    let _guard = SERVER.lock().await;
    let client = connect().await;

    client.execute(Play::new(1, 10).clip(CLIP_3S)).await.unwrap();
    client.execute(Loadbg::new(1, 10, CLIP_10S).auto(true)).await.unwrap();
    eventually(
        "clip corto al aire",
        || foreground(&client, 1, 10),
        |fg| fg.file_name() == Some(CLIP_3S),
    )
    .await;
    let start = Instant::now();
    eventually(
        "encadena solo",
        || foreground(&client, 1, 10),
        |fg| fg.file_name() == Some(CLIP_10S),
    )
    .await;
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
#[ignore = "necesita un CasparCG real"]
async fn load_deja_el_clip_detenido() {
    let _guard = SERVER.lock().await;
    let client = connect().await;

    client.execute(Load::new(1, 10).clip(CLIP_10S).seek(50)).await.unwrap();
    let fg = eventually(
        "queda cargado y detenido",
        || foreground(&client, 1, 10),
        // SEEK 50 a 25 cuadros por segundo: detenido en el segundo 2. CasparCG tarda
        // unos cuadros en informar la posición después de responder el LOAD.
        |fg| fg.file_name() == Some(CLIP_10S) && fg.is_paused() == Some(true) && position(fg) == 2.0,
    )
    .await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    let later = foreground(&client, 1, 10).await;
    assert!((position(&later) - position(&fg)).abs() < 0.1, "LOAD no debe avanzar");

    client.execute(Play::new(1, 10)).await.unwrap();
    eventually(
        "parte con PLAY",
        || foreground(&client, 1, 10),
        |fg| fg.is_paused() == Some(false),
    )
    .await;
}

#[tokio::test]
#[ignore = "necesita un CasparCG real"]
async fn acepta_transiciones_filtros_y_modo_de_escala() {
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
        "clip con filtros al aire",
        || foreground(&client, 1, 10),
        |fg| fg.file_name() == Some(CLIP_10S),
    )
    .await;
    // IN 25 LENGTH 50 a 25 cuadros por segundo: un tramo de 2 segundos desde el segundo 1.
    assert_eq!(fg.file_clip(), Some((1.0, 2.0)));
    client
        .execute(Play::new(1, 10).clip(CLIP_10S).out_point(100).seekable(1))
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "necesita un CasparCG real"]
async fn los_errores_de_casparcg_llegan_con_su_codigo() {
    let _guard = SERVER.lock().await;
    let client = connect().await;

    let error = client.execute(Play::new(1, 10).clip("NO_EXISTE")).await.unwrap_err();
    assert!(error.as_command().is_some_and(|e| e.is_not_found()), "{error}");

    // Nombres con comillas y barras llegan enteros: CasparCG busca el archivo y no lo encuentra.
    let error = client
        .execute(Play::new(1, 10).clip(r#"raro "con" \barras\"#))
        .await
        .unwrap_err();
    assert_eq!(error.code(), Some(404), "{error}");

    // CLEAR_ON_404 responde 404 igual, y deja la capa sin el clip anterior.
    client.execute(Play::new(1, 10).clip(CLIP_10S)).await.unwrap();
    let error = client
        .execute(Play::new(1, 10).clip("NO_EXISTE").clear_on_404(true))
        .await
        .unwrap_err();
    assert_eq!(error.code(), Some(404));
    eventually(
        "la capa ya no muestra el clip",
        || foreground(&client, 1, 10),
        |fg| fg.file_name().is_none(),
    )
    .await;

    // Un canal que no existe: CasparCG 2.5.1 responde 400 con el comando repetido.
    let error = client.execute(Play::new(9, 10).clip(CLIP_10S)).await.unwrap_err();
    let command = error.as_command().unwrap();
    assert_eq!(command.code(), 400);
    assert!(command.response.data[0].contains("PLAY 9-10"));

    let error = client.execute(Custom::new("NO_ES_UN_COMANDO")).await.unwrap_err();
    assert_eq!(error.code(), Some(400));

    // Después de los errores la conexión sigue sirviendo.
    assert!(client.is_connected());
    client.execute(Play::new(1, 10).clip(CLIP_10S)).await.unwrap();
}

#[tokio::test]
#[ignore = "necesita un CasparCG real"]
async fn clear_vacia_la_capa_o_el_canal_y_los_canales_son_independientes() {
    let _guard = SERVER.lock().await;
    let client = connect().await;

    client.execute(Play::new(1, 10).clip(CLIP_10S)).await.unwrap();
    client.execute(Play::new(1, 20).clip(STILL)).await.unwrap();
    client
        .execute(Play::new(2, 10).clip(CLIP_3S).looping(true))
        .await
        .unwrap();
    let info = eventually(
        "dos capas con contenido",
        || async { client.execute(InfoChannel::new(1)).await.unwrap() },
        |info| info.layers.iter().filter(|l| !l.foreground.is_empty()).count() == 2,
    )
    .await;
    assert_eq!(info.layers.iter().map(|l| l.layer).collect::<Vec<_>>(), vec![10, 20]);

    client.execute(Clear::layer(1, 10)).await.unwrap();
    eventually(
        "queda solo la capa 20",
        || foreground(&client, 1, 10),
        ProducerInfo::is_empty,
    )
    .await;
    assert!(!foreground(&client, 1, 20).await.is_empty());

    client.execute(Clear::channel(1)).await.unwrap();
    eventually("canal 1 vacío", || foreground(&client, 1, 20), ProducerInfo::is_empty).await;

    // El canal 2 no se enteró de nada.
    assert_eq!(foreground(&client, 2, 10).await.file_name(), Some(CLIP_3S));
}

#[tokio::test]
#[ignore = "necesita un CasparCG real"]
async fn osc_subscribe_y_unsubscribe() {
    let _guard = SERVER.lock().await;
    let client = connect().await;
    client.execute(OscSubscribe::new(6351)).await.unwrap();
    client.execute(OscUnsubscribe::new(6351)).await.unwrap();
    let error = client
        .execute(Custom::new("OSC SUBSCRIBE no_es_puerto"))
        .await
        .unwrap_err();
    assert_eq!(error.code(), Some(403), "{error}");
}

#[tokio::test]
#[ignore = "necesita un CasparCG real"]
async fn muchos_comandos_a_la_vez_se_emparejan_bien() {
    let _guard = SERVER.lock().await;
    let client = connect().await;
    client
        .execute(Play::new(1, 10).clip(CLIP_10S).looping(true))
        .await
        .unwrap();

    // Mezcla de respuestas de una línea, de varias y con XML, todas en vuelo a la vez.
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
