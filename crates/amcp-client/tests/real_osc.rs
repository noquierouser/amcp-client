//! Pruebas del estado por OSC contra un CasparCG real.
//!
//! Como las de `real_casparcg.rs`, están marcadas `#[ignore]` y NUNCA deben apuntarse
//! al CasparCG que emite. Además, CasparCG manda el OSC a la dirección desde la que ve
//! llegar la conexión AMCP, así que tienen que correr donde esa dirección las alcance.
//! Con el servidor de pruebas en contenedor, eso es dentro de su misma red:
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

/// Las pruebas comparten un servidor, así que corren de a una.
static SERVER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Rig {
    client: Client,
    receiver: OscReceiver,
    state: OscState,
    port: u16,
}

impl Rig {
    /// Conecta, limpia los canales y se suscribe al OSC.
    async fn start() -> Rig {
        let host =
            std::env::var("AMCP_TEST_HOST").expect("falta AMCP_TEST_HOST: estas pruebas necesitan un CasparCG real");
        let amcp_port = std::env::var("AMCP_TEST_PORT")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(5250);
        let client = Client::new(Options::new(host, amcp_port));
        client
            .wait_connected(Duration::from_secs(10))
            .await
            .expect("no se pudo conectar al CasparCG de pruebas");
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
        // Espera a que los canales se vean limpios, por si quedaba algo de otra prueba.
        rig.until("los dos canales limpios", |s| {
            [1, 2].iter().all(|n| {
                s.channel(*n)
                    .is_some_and(|c| c.layers().is_empty() && c.format().is_some())
            })
        })
        .await;
        rig
    }

    /// Recibe paquetes hasta que el estado cumpla la condición.
    async fn until(&mut self, what: &str, ok: impl Fn(&OscState) -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            if ok(&self.state) {
                return;
            }
            match tokio::time::timeout_at(deadline, self.receiver.recv()).await {
                Ok(received) => {
                    self.state
                        .apply(&received.expect("llegó un paquete OSC inválido").packet);
                }
                Err(_) => panic!("no ocurrió a tiempo: {what}"),
            }
        }
    }

    /// Recibe durante un rato y devuelve cuántos paquetes llegaron.
    async fn listen(&mut self, time: Duration) -> usize {
        let deadline = tokio::time::Instant::now() + time;
        let mut count = 0;
        while let Ok(received) = tokio::time::timeout_at(deadline, self.receiver.recv()).await {
            self.state
                .apply(&received.expect("llegó un paquete OSC inválido").packet);
            count += 1;
        }
        count
    }

    fn position(&self, channel: u32, layer: u32) -> Option<f64> {
        Some(self.state.channel(channel)?.layer(layer).foreground().time()?.0)
    }
}

#[tokio::test]
#[ignore = "necesita un CasparCG real"]
async fn llega_el_estado_de_los_dos_canales_en_cada_cuadro() {
    let _guard = SERVER.lock().await;
    let mut rig = Rig::start().await;
    for n in [1, 2] {
        let channel = rig.state.channel(n).unwrap();
        assert_eq!(channel.format(), Some("720p2500"));
        assert_eq!(channel.framerate(), Some((25, 1)));
    }
    // Dos canales a 25 cuadros: unos 50 paquetes por segundo.
    let count = rig.listen(Duration::from_secs(2)).await;
    assert!((85..=115).contains(&count), "llegaron {count} paquetes en 2 s");
    let first = rig.state.channel(1).unwrap().time_tag().unwrap();
    rig.listen(Duration::from_millis(400)).await;
    assert!(
        rig.state.channel(1).unwrap().time_tag().unwrap() > first,
        "el contador no avanza"
    );
}

#[tokio::test]
#[ignore = "necesita un CasparCG real"]
async fn sigue_un_clip_en_reproduccion_pausa_y_detencion() {
    let _guard = SERVER.lock().await;
    let mut rig = Rig::start().await;
    rig.client.execute(Play::new(1, 10).clip(CLIP_10S)).await.unwrap();
    rig.until("el clip corriendo", |s| {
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

    // El tiempo avanza a la par del reloj.
    let before = rig.position(1, 10).unwrap();
    let clock = Instant::now();
    rig.listen(Duration::from_secs(1)).await;
    let advanced = rig.position(1, 10).unwrap() - before;
    let elapsed = clock.elapsed().as_secs_f64();
    assert!((advanced - elapsed).abs() < 0.15, "avanzó {advanced} s en {elapsed} s");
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
    rig.until("la pausa", |s| {
        s.channel(1).unwrap().layer(10).foreground().is_paused() == Some(true)
    })
    .await;
    rig.listen(Duration::from_millis(200)).await;
    let frozen = rig.position(1, 10).unwrap();
    rig.listen(Duration::from_millis(600)).await;
    assert_eq!(rig.position(1, 10), Some(frozen), "el tiempo siguió corriendo en pausa");

    rig.client.execute(Resume::new(1, 10)).await.unwrap();
    rig.until("la reanudación", |s| {
        let fg = s.channel(1).unwrap().layer(10).foreground();
        fg.is_paused() == Some(false) && fg.time().is_some_and(|t| t.0 > frozen + 0.2)
    })
    .await;

    rig.client.execute(Stop::new(1, 10)).await.unwrap();
    rig.until("la detención", |s| {
        let fg = s.channel(1).unwrap().layer(10).foreground();
        fg.is_empty() && fg.time().is_none() && fg.file_name().is_none()
    })
    .await;
    // STOP deja la capa informada, pero vacía.
    assert!(rig.state.channel(1).unwrap().layer(10).exists());
}

#[tokio::test]
#[ignore = "necesita un CasparCG real"]
async fn coincide_con_lo_que_dice_info() {
    let _guard = SERVER.lock().await;
    let mut rig = Rig::start().await;
    rig.client
        .execute(Play::new(2, 7).clip(CLIP_10S).seek(50).length(100).looping(true))
        .await
        .unwrap();
    rig.until("el clip corriendo", |s| {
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
    // SEEK 50 LENGTH 100 a 25 cuadros: el tramo va de 2 s a 6 s.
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
        "INFO dice {by_info} s y OSC dice {by_osc} s"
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
#[ignore = "necesita un CasparCG real"]
async fn loadbg_auto_se_ve_venir_y_luego_entra() {
    let _guard = SERVER.lock().await;
    let mut rig = Rig::start().await;
    rig.client.execute(Play::new(1, 10).clip(CLIP_3S)).await.unwrap();
    rig.client
        .execute(Loadbg::new(1, 10, CLIP_10S).auto(true))
        .await
        .unwrap();
    rig.until("el segundo plano cargado", |s| {
        let layer = s.channel(1).unwrap().layer(10);
        layer.background().file_name() == Some(CLIP_10S) && layer.foreground().frames_left().is_some()
    })
    .await;
    let layer = rig.state.channel(1).unwrap().layer(10);
    assert_eq!(layer.foreground().file_name(), Some(CLIP_3S));
    assert_eq!(layer.background().transition().unwrap().kind, "cut");
    let first = layer.foreground().frames_left().unwrap();
    assert!((1..=75).contains(&first), "frames_left = {first}");

    // La cuenta baja un cuadro por cuadro.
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
        "bajó de {first} a {later} en 0,8 s"
    );

    rig.until("el relevo automático", |s| {
        s.channel(1).unwrap().layer(10).foreground().file_name() == Some(CLIP_10S)
    })
    .await;
    rig.until("el segundo plano vacío", |s| {
        let layer = s.channel(1).unwrap().layer(10);
        layer.background().is_empty() && layer.foreground().frames_left().is_none()
    })
    .await;
    assert!(rig.position(1, 10).unwrap() < 1.0);
}

#[tokio::test]
#[ignore = "necesita un CasparCG real"]
async fn muestra_el_avance_de_una_transicion() {
    let _guard = SERVER.lock().await;
    let mut rig = Rig::start().await;
    rig.client.execute(Play::new(2, 5).clip(CLIP_10S)).await.unwrap();
    rig.until("el clip corriendo", |s| {
        s.channel(2).unwrap().layer(5).foreground().producer() == Some("ffmpeg")
    })
    .await;
    let mix = Transition::new(TransitionType::Mix, 50);
    rig.client
        .execute(Play::new(2, 5).clip(STILL).transition(mix))
        .await
        .unwrap();
    rig.until("la transición andando", |s| {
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

    rig.until("el fin de la transición", |s| {
        let fg = s.channel(2).unwrap().layer(5).foreground();
        fg.producer() == Some("image") && fg.transition().is_none()
    })
    .await;
    let fg = rig.state.channel(2).unwrap().layer(5).foreground();
    assert!(fg.file_path().unwrap().ends_with("AMCP_TEST_STILL.png"));
    // Una imagen fija no informa nombre ni tiempos.
    assert_eq!(fg.file_name(), None);
    assert_eq!(fg.time(), None);
}

#[tokio::test]
#[ignore = "necesita un CasparCG real"]
async fn clear_retira_las_capas_del_estado() {
    let _guard = SERVER.lock().await;
    let mut rig = Rig::start().await;
    rig.client.execute(Play::new(1, 10).clip(CLIP_10S)).await.unwrap();
    rig.client.execute(Play::new(1, 20).clip(STILL)).await.unwrap();
    rig.client
        .execute(Play::new(2, 10).clip(CLIP_3S).looping(true))
        .await
        .unwrap();
    rig.until("las tres capas", |s| {
        s.channel(1).unwrap().layers() == vec![10, 20] && s.channel(2).unwrap().layers() == vec![10]
    })
    .await;

    rig.client.execute(Clear::layer(1, 20)).await.unwrap();
    rig.until("la capa 20 retirada", |s| s.channel(1).unwrap().layers() == vec![10])
        .await;
    rig.client.execute(Clear::channel(1)).await.unwrap();
    rig.until("el canal 1 vacío", |s| s.channel(1).unwrap().layers().is_empty())
        .await;
    // El otro canal no se toca.
    rig.listen(Duration::from_millis(200)).await;
    assert_eq!(fg_name(&rig, 2, 10).as_deref(), Some(CLIP_3S));
}

#[tokio::test]
#[ignore = "necesita un CasparCG real"]
async fn unsubscribe_corta_el_envio() {
    let _guard = SERVER.lock().await;
    let mut rig = Rig::start().await;
    assert!(rig.listen(Duration::from_millis(500)).await > 10);
    rig.client.execute(OscUnsubscribe::new(rig.port)).await.unwrap();
    rig.listen(Duration::from_millis(300)).await;
    assert_eq!(
        rig.listen(Duration::from_millis(700)).await,
        0,
        "siguió llegando OSC tras OSC UNSUBSCRIBE"
    );
}

#[tokio::test]
#[ignore = "necesita un CasparCG real"]
async fn la_suscripcion_muere_con_la_conexion_amcp() {
    let _guard = SERVER.lock().await;
    let mut rig = Rig::start().await;
    assert!(rig.listen(Duration::from_millis(500)).await > 10);
    rig.client.disconnect();
    rig.listen(Duration::from_millis(500)).await;
    assert_eq!(
        rig.listen(Duration::from_millis(700)).await,
        0,
        "siguió llegando OSC sin conexión AMCP"
    );

    // Al reconectar no vuelve sola: hay que suscribirse de nuevo.
    rig.client.connect();
    rig.client.wait_connected(Duration::from_secs(10)).await.unwrap();
    assert_eq!(
        rig.listen(Duration::from_millis(700)).await,
        0,
        "el OSC volvió sin pedirlo"
    );
    rig.client.execute(OscSubscribe::new(rig.port)).await.unwrap();
    assert!(rig.listen(Duration::from_millis(500)).await > 10);
}

#[tokio::test]
#[ignore = "necesita un CasparCG real"]
async fn un_canal_cargado_llega_en_varios_paquetes_y_no_parpadea() {
    let _guard = SERVER.lock().await;
    let mut rig = Rig::start().await;
    let layers: Vec<u32> = (1..=12).collect();
    for layer in &layers {
        rig.client
            .execute(Play::new(1, *layer as u16).clip(CLIP_10S).looping(true))
            .await
            .unwrap();
    }
    rig.until("las doce capas corriendo", |s| {
        let channel = s.channel(1).unwrap();
        channel.layers() == layers && layers.iter().all(|l| channel.layer(*l).foreground().time().is_some())
    })
    .await;

    // Con doce capas el estado del canal no cabe en un paquete: CasparCG lo reparte
    // en varios con el mismo contador. Ninguna capa puede desaparecer entre medio.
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
            "una capa perdió su tiempo"
        );
        assert_eq!(channel.format(), Some("720p2500"));
    }
    assert!((20..=30).contains(&tags), "{tags} cuadros en 1 s");
    assert!(
        packets >= tags * 2,
        "{packets} paquetes para {tags} cuadros: el estado no vino repartido"
    );
}
