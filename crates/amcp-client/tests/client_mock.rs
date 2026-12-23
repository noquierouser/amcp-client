//! Pruebas del cliente contra el servidor AMCP simulado.
//!
//! Cubren la base de conexión: emparejar respuestas, tiempos de espera,
//! reconexión y vigilancia por `PING`. Usan tiempos cortos y reloj real.

use std::time::{Duration, Instant};

use amcp_client::command::{Call, Cinf, ClipType, Cls, Custom, GetVersion, Info, InfoChannel, Loadbg, Play, Stop};
use amcp_client::mock::{MockServer, Reply};
use amcp_client::{Client, ConnectionState, DisconnectReason, Error, Event, Options, Version};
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
    }
}

async fn connected(server: &MockServer) -> Client {
    let client = Client::new(options(server.port()));
    client.wait_connected(WAIT).await.expect("no conectó");
    client
}

async fn wait_for(what: &str, mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < WAIT, "no ocurrió a tiempo: {what}");
        tokio::time::sleep(5 * MS).await;
    }
}

async fn next_event(events: &mut broadcast::Receiver<Event>, what: &str, wanted: impl Fn(&Event) -> bool) -> Event {
    let search = async {
        loop {
            let event = events.recv().await.expect("se cerró el canal de avisos");
            if wanted(&event) {
                return event;
            }
        }
    };
    tokio::time::timeout(WAIT, search)
        .await
        .unwrap_or_else(|_| panic!("no llegó el aviso: {what}"))
}

/// Los comandos que recibió el servidor, sin los `VERSION` del saludo.
fn commands(server: &MockServer) -> Vec<String> {
    server.received().into_iter().filter(|c| c != "VERSION").collect()
}

#[tokio::test]
async fn conecta_y_detecta_la_version() {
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
async fn sin_conexion_automatica_espera_a_connect() {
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
async fn manda_el_comando_y_recibe_la_respuesta() {
    let server = MockServer::start().await;
    let client = connected(&server).await;

    client.execute(Play::new(1, 10).clip("AMB")).await.unwrap();
    client
        .execute(Loadbg::new(1, 10, "con espacio").auto(true))
        .await
        .unwrap();
    client.execute(Stop::new(1, 10)).await.unwrap();

    assert_eq!(
        commands(&server),
        vec![r#"PLAY 1-10 "AMB""#, r#"LOADBG 1-10 "con espacio" AUTO"#, "STOP 1-10"]
    );
}

#[tokio::test]
async fn entrega_datos_con_tipo() {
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
async fn un_codigo_de_error_es_un_error() {
    let server = MockServer::start().await;
    server.on("PLAY", Reply::status("404 PLAY FAILED"));
    server.on("STOP", Reply::status("504 QUEUE OVERFLOW"));
    let client = connected(&server).await;

    let error = client.execute(Play::new(1, 10).clip("NOPE")).await.unwrap_err();
    let command = error.as_command().expect("debía ser un error de comando");
    assert_eq!(command.code(), 404);
    assert!(command.is_not_found());
    assert_eq!(command.command, r#"PLAY 1-10 "NOPE""#);
    assert_eq!(command.response.action(), Some("PLAY"));

    let error = client.execute(Stop::new(1, 10)).await.unwrap_err();
    assert!(error.as_command().unwrap().is_queue_overflow());

    // Un comando que CasparCG no entiende: 400 con el comando repetido como dato.
    let error = client.execute(Custom::new("FOO BAR")).await.unwrap_err();
    let command = error.as_command().unwrap();
    assert_eq!(command.code(), 400);
    assert_eq!(command.response.data.len(), 1);
    assert!(command.response.data[0].ends_with("FOO BAR"));

    // La conexión sigue sirviendo después de los errores.
    client.execute(Loadbg::new(1, 10, "AMB")).await.unwrap();
}

#[tokio::test]
async fn datos_que_no_se_entienden_son_un_error_de_lectura() {
    let server = MockServer::start().await;
    server.on("INFO 1", Reply::data("201 INFO OK", "esto no es xml"));
    let client = connected(&server).await;
    assert!(matches!(
        client.execute(InfoChannel::new(1)).await,
        Err(Error::Parse { .. })
    ));
}

#[tokio::test]
async fn empareja_respuestas_que_llegan_en_otro_orden() {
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
async fn muchos_comandos_a_la_vez_desde_varios_clones() {
    let server = MockServer::start().await;
    let client = connected(&server).await;

    let mut tasks = Vec::new();
    for n in 0..200u32 {
        let client = client.clone();
        tasks.push(tokio::spawn(async move {
            let raw = client.execute(Custom::new(format!("CALL 1-10 ECO {n}"))).await.unwrap();
            assert_eq!(raw.text, "CALL OK");
        }));
    }
    for task in tasks {
        task.await.unwrap();
    }
    assert_eq!(commands(&server).len(), 200);
}

#[tokio::test]
async fn lee_respuestas_fragmentadas() {
    let server = MockServer::start().await;
    let lines: Vec<String> = (0..5)
        .map(|n| format!(r#""CARPETA/CLIP ÑANDÚ {n}"  MOVIE  {n} 20230609070542 250 1/25"#))
        .collect();
    server.on("CLS", Reply::list("200 CLS OK", &lines));
    let client = connected(&server).await;
    // Trozos de 3 bytes: cortan líneas, fines de línea y caracteres de varios bytes.
    server.set_chunk_size(3);

    let clips = client.execute(Cls::new()).await.unwrap();
    assert_eq!(clips.len(), 5);
    assert_eq!(clips[4].clip, "CARPETA/CLIP ÑANDÚ 4");
    client.execute(Play::new(1, 10).clip("AMB")).await.unwrap();
}

#[tokio::test]
async fn sin_respuesta_se_agota_el_tiempo_y_la_tardia_se_avisa() {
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
    assert!(waited >= 280 * MS && waited < 440 * MS, "esperó {waited:?}");

    // La respuesta llega igual, tarde, y no se le entrega a nadie.
    let event = next_event(&mut events, "respuesta sin dueño", |e| {
        matches!(e, Event::Unmatched(_))
    })
    .await;
    let Event::Unmatched(response) = event else {
        unreachable!()
    };
    assert_eq!(response.text, "PLAY OK");

    // Un tiempo agotado no bota la conexión.
    assert!(client.is_connected());
    client.execute(Stop::new(1, 10)).await.unwrap();
}

#[tokio::test]
async fn sin_servidor_los_comandos_fallan_de_inmediato() {
    let port = MockServer::start().await.stop().await;
    let client = Client::new(options(port));
    let mut events = client.events();

    next_event(&mut events, "fallo de conexión", |e| {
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
async fn un_comando_con_salto_de_linea_no_se_manda() {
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
    // Dentro de un texto entre comillas, el salto se escapa y el comando sí sale en una línea.
    client.execute(Play::new(1, 10).clip("dos\nlíneas")).await.unwrap();
    assert_eq!(commands(&server), vec![r#"PLAY 1-10 "dos\nlíneas""#]);
}

#[tokio::test]
async fn si_se_corta_la_conexion_lo_pendiente_falla_y_reconecta() {
    let server = MockServer::start().await;
    server.on("PLAY", Reply::none());
    let client = connected(&server).await;
    let mut events = client.events();

    let pending = client.send(Play::new(1, 10).clip("AMB")).await.unwrap();
    wait_for("llega el PLAY", || commands(&server).len() == 1).await;
    server.disconnect_clients();

    assert_eq!(pending.response().await.unwrap_err(), Error::Disconnected);
    assert_eq!(
        next_event(&mut events, "desconectado", |e| matches!(e, Event::Disconnected(_))).await,
        Event::Disconnected(DisconnectReason::ClosedByServer)
    );
    next_event(&mut events, "reconectado", |e| matches!(e, Event::Connected(_))).await;
    assert_eq!(server.total_connections(), 2);

    // Al reconectar no se repite ningún comando anterior.
    assert_eq!(commands(&server), vec![r#"PLAY 1-10 "AMB""#]);
    client.execute(Stop::new(1, 10)).await.unwrap();
}

#[tokio::test]
async fn corte_en_medio_de_una_respuesta_no_contamina_la_siguiente() {
    let server = MockServer::start().await;
    server.on("CLS", Reply::none());
    let client = connected(&server).await;
    let mut events = client.events();

    let pending = client.send(Cls::new()).await.unwrap();
    wait_for("llega el CLS", || commands(&server).len() == 1).await;
    // Media respuesta de lista, sin su final, y se corta.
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
async fn reconecta_cuando_el_servidor_vuelve() {
    let server = MockServer::start().await;
    let client = connected(&server).await;
    let mut events = client.events();

    let port = server.stop().await;
    next_event(&mut events, "desconectado", |e| matches!(e, Event::Disconnected(_))).await;
    next_event(&mut events, "fallo al reintentar", |e| {
        matches!(e, Event::ConnectFailed(_))
    })
    .await;
    assert_eq!(client.execute(Play::new(1, 10)).await, Err(Error::NotConnected));
    assert_eq!(client.state(), ConnectionState::Connecting);

    let server = MockServer::start_on(port).await.unwrap();
    next_event(&mut events, "reconectado", |e| matches!(e, Event::Connected(_))).await;
    client.execute(Play::new(1, 10).clip("AMB")).await.unwrap();
    assert_eq!(commands(&server), vec![r#"PLAY 1-10 "AMB""#]);
}

#[tokio::test]
async fn si_deja_de_responder_ping_se_da_por_caida_y_reconecta() {
    let server = MockServer::start().await;
    let client = connected(&server).await;
    let mut events = client.events();

    // El servidor queda colgado: la conexión sigue abierta, pero no responde PING.
    server.set_answer_ping(false);
    let start = Instant::now();
    assert_eq!(
        next_event(&mut events, "caída por PING", |e| matches!(e, Event::Disconnected(_))).await,
        Event::Disconnected(DisconnectReason::PingTimeout)
    );
    let detected = start.elapsed();
    // Intervalo de 100 ms: se detecta entre 2 y 3 intervalos después de dejar de responder.
    assert!(
        detected >= 190 * MS && detected < 450 * MS,
        "se detectó en {detected:?}"
    );
    assert!(!client.is_connected());
    assert_eq!(client.execute(Play::new(1, 10)).await, Err(Error::NotConnected));

    // Mientras no responda PING, los reintentos no se dan por buenos.
    next_event(&mut events, "reintento fallido", |e| {
        matches!(e, Event::ConnectFailed(_))
    })
    .await;
    assert!(!client.is_connected());

    server.set_answer_ping(true);
    next_event(&mut events, "reconectado", |e| matches!(e, Event::Connected(_))).await;
    client.execute(Play::new(1, 10).clip("AMB")).await.unwrap();
}

#[tokio::test]
async fn la_conexion_ociosa_se_mantiene_con_ping() {
    let server = MockServer::start().await;
    let client = connected(&server).await;
    let mut events = client.events();
    tokio::time::sleep(600 * MS).await;
    assert!(client.is_connected());
    assert_eq!(server.total_connections(), 1);
    assert!(events.try_recv().is_err(), "no debía haber avisos");
}

#[tokio::test]
async fn sin_vigilancia_conecta_sin_mandar_ping() {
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
async fn ping_mide_la_respuesta() {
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
async fn disconnect_cierra_y_no_reintenta() {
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
    wait_for("el servidor ve el cierre", || server.connection_count() == 0).await;

    tokio::time::sleep(250 * MS).await;
    assert_eq!(client.state(), ConnectionState::Disconnected);
    assert_eq!(server.total_connections(), 1, "no debía reintentar");
    assert_eq!(client.execute(Stop::new(1, 10)).await, Err(Error::NotConnected));

    client.connect();
    client.wait_connected(WAIT).await.unwrap();
    assert_eq!(server.total_connections(), 2);
}

#[tokio::test]
async fn connect_to_cambia_de_servidor() {
    let first = MockServer::start().await;
    let second = MockServer::start().await;
    second.set_version("2.3.0 N/A Stable");
    let client = connected(&first).await;

    client.connect_to("127.0.0.1", second.port());
    wait_for("conecta al segundo", || {
        client
            .server_version()
            .is_some_and(|v| v.full_version == "2.3.0 N/A Stable")
    })
    .await;
    wait_for("suelta el primero", || first.connection_count() == 0).await;
    client.execute(Play::new(1, 10).clip("AMB")).await.unwrap();
    assert!(commands(&first).is_empty());
    assert_eq!(commands(&second).len(), 1);
}

#[tokio::test]
async fn soltar_el_cliente_cierra_la_conexion() {
    let server = MockServer::start().await;
    let client = connected(&server).await;
    let clone = client.clone();
    drop(client);
    tokio::time::sleep(50 * MS).await;
    assert_eq!(server.connection_count(), 1, "queda un clon vivo");
    drop(clone);
    wait_for("se cierra la conexión", || server.connection_count() == 0).await;
}

#[tokio::test]
async fn con_casparcg_2_1_arma_los_comandos_a_la_antigua() {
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
async fn la_version_se_puede_forzar() {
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
async fn version_no_soportada_conecta_con_la_familia_por_defecto_y_avisa() {
    let server = MockServer::start().await;
    server.set_version("2.0.7.e9fc25a Stable");
    let client = Client::new(options(server.port()));
    let mut events = client.events();
    next_event(&mut events, "advertencia", |e| matches!(e, Event::Warning(_))).await;
    let info = client.wait_connected(WAIT).await.unwrap();
    assert_eq!((info.version, info.detected), (Version::V23, false));
}

#[tokio::test]
async fn si_no_responde_version_conecta_igual_y_avisa() {
    let server = MockServer::start().await;
    server.on("VERSION", Reply::none());
    let client = Client::new(options(server.port()));
    let mut events = client.events();
    next_event(&mut events, "advertencia", |e| matches!(e, Event::Warning(_))).await;
    let info = client.wait_connected(WAIT).await.unwrap();
    assert_eq!(
        (info.version, info.detected, info.full_version.as_str()),
        (Version::V23, false, "")
    );
    client.execute(Play::new(1, 10).clip("AMB")).await.unwrap();
}

#[tokio::test]
async fn una_linea_desconocida_se_avisa_y_no_rompe_nada() {
    let server = MockServer::start().await;
    let client = connected(&server).await;
    let mut events = client.events();
    server.push("esto no es AMCP\r\n202 PLAY OK\r\n");
    assert_eq!(
        next_event(&mut events, "línea desconocida", |e| matches!(
            e,
            Event::Unrecognized(_)
        ))
        .await,
        Event::Unrecognized("esto no es AMCP".into())
    );
    // Una respuesta sin identificador tampoco tiene dueño.
    next_event(&mut events, "respuesta sin dueño", |e| {
        matches!(e, Event::Unmatched(_))
    })
    .await;
    client.execute(Play::new(1, 10).clip("AMB")).await.unwrap();
}
