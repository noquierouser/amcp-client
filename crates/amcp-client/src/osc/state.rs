//! El estado de los canales, armado a partir de los paquetes OSC.
//!
//! CasparCG publica por OSC el estado completo de cada canal en cada cuadro: no manda
//! cambios, manda todo otra vez. Lo que deja de existir (una capa que se limpió, el
//! tiempo de un clip que terminó) simplemente deja de venir. [`OscState`] junta esos
//! paquetes y mantiene la última foto de cada canal.

use std::collections::BTreeMap;
use std::time::Instant;

use super::codec::{OscPacket, OscValue};

/// Si llega un contador menor que el vigente por hasta esta diferencia, se toma como un
/// paquete atrasado y se descarta. Si es menor por más, se asume que el servidor
/// reinició (su contador parte de cero) y el canal se arma de nuevo.
const REORDER_WINDOW: u64 = 1024;

#[derive(Debug, Clone)]
struct Entry {
    args: Vec<OscValue>,
    generation: u64,
}

/// La última foto conocida de un canal.
#[derive(Debug, Clone, Default)]
pub struct ChannelState {
    values: BTreeMap<String, Entry>,
    tag: Option<u64>,
    generation: u64,
    updated: Option<Instant>,
}

impl ChannelState {
    /// Los valores de una ruta relativa al canal, por ejemplo
    /// `stage/layer/10/foreground/file/time`.
    pub fn get(&self, path: &str) -> Option<&[OscValue]> {
        self.values.get(path).map(|e| e.args.as_slice())
    }

    /// Todas las rutas vigentes del canal con sus valores, en orden alfabético.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &[OscValue])> {
        self.values.iter().map(|(k, e)| (k.as_str(), e.args.as_slice()))
    }

    /// El formato de video, por ejemplo `720p2500`.
    pub fn format(&self) -> Option<&str> {
        self.get("format")?.first()?.as_str()
    }

    /// Los cuadros por segundo como fracción: `(25, 1)` o `(30000, 1001)`.
    pub fn framerate(&self) -> Option<(i64, i64)> {
        pair_i64(self.get("framerate")?)
    }

    /// Los números de las capas que el canal informa, de menor a mayor.
    pub fn layers(&self) -> Vec<u32> {
        let mut layers = Vec::new();
        for key in self.values.range("stage/layer/".to_owned()..).map(|(k, _)| k) {
            let Some(rest) = key.strip_prefix("stage/layer/") else {
                break;
            };
            if let Some(n) = rest.split('/').next().and_then(|n| n.parse().ok())
                && layers.last() != Some(&n)
                && !layers.contains(&n)
            {
                layers.push(n);
            }
        }
        layers.sort_unstable();
        layers
    }

    /// Una capa del canal. Siempre devuelve algo: si la capa no existe, sus datos vienen vacíos.
    pub fn layer(&self, layer: u32) -> LayerState<'_> {
        LayerState { channel: self, layer }
    }

    /// Cuándo llegó el último paquete de este canal. Sirve para notar que el OSC se calló.
    pub fn updated(&self) -> Option<Instant> {
        self.updated
    }

    /// El contador del último lote recibido para este canal.
    pub fn time_tag(&self) -> Option<u64> {
        self.tag
    }
}

/// Una capa dentro de un [`ChannelState`].
#[derive(Debug, Clone, Copy)]
pub struct LayerState<'a> {
    channel: &'a ChannelState,
    layer: u32,
}

impl<'a> LayerState<'a> {
    pub fn number(&self) -> u32 {
        self.layer
    }

    /// Lo que la capa está mostrando.
    pub fn foreground(&self) -> ProducerState<'a> {
        ProducerState {
            channel: self.channel,
            prefix: format!("stage/layer/{}/foreground/", self.layer),
        }
    }

    /// Lo que la capa tiene cargado para después (`LOADBG`).
    pub fn background(&self) -> ProducerState<'a> {
        ProducerState {
            channel: self.channel,
            prefix: format!("stage/layer/{}/background/", self.layer),
        }
    }

    /// Si el canal informa esta capa.
    pub fn exists(&self) -> bool {
        self.foreground().producer().is_some() || self.background().producer().is_some()
    }
}

/// El primer plano o el segundo plano de una capa.
#[derive(Debug, Clone)]
pub struct ProducerState<'a> {
    channel: &'a ChannelState,
    prefix: String,
}

impl<'a> ProducerState<'a> {
    /// Los valores de una ruta relativa a este plano, por ejemplo `file/time`.
    pub fn get(&self, path: &str) -> Option<&'a [OscValue]> {
        self.channel.get(&format!("{}{path}", self.prefix))
    }

    fn text(&self, path: &str) -> Option<&'a str> {
        self.get(path)?.first()?.as_str()
    }

    /// El tipo de productor: `ffmpeg`, `image`, `transition`, `empty`, etc.
    ///
    /// Mientras dura una transición, y también durante los primeros cuadros de un
    /// `PLAY` directo, vale `transition`; el productor de destino está en
    /// [`ProducerState::transition`].
    pub fn producer(&self) -> Option<&'a str> {
        self.text("producer")
    }

    /// Si no hay nada: la capa no existe o su productor es `empty`.
    pub fn is_empty(&self) -> bool {
        matches!(self.producer(), None | Some("empty"))
    }

    /// El nombre del clip, como lo conoce CasparCG (sin carpeta de medios ni extensión).
    /// Las imágenes fijas no lo informan; para ellas está [`ProducerState::file_path`].
    pub fn file_name(&self) -> Option<&'a str> {
        self.text("file/name")
    }

    /// La ruta completa del archivo en el servidor.
    pub fn file_path(&self) -> Option<&'a str> {
        self.text("file/path")
    }

    /// `(posición, duración)` en segundos. La posición se mide desde el inicio del
    /// archivo, no desde el punto de entrada. Solo viene mientras el clip corre o está en pausa.
    pub fn time(&self) -> Option<(f64, f64)> {
        pair_f64(self.get("file/time")?)
    }

    /// `(entrada, duración)` del tramo que se reproduce, en segundos.
    pub fn clip(&self) -> Option<(f64, f64)> {
        pair_f64(self.get("file/clip")?)
    }

    /// Los segundos que faltan para que termine el tramo que se reproduce, calculados
    /// con [`ProducerState::time`] y [`ProducerState::clip`].
    pub fn remaining(&self) -> Option<f64> {
        let (position, total) = self.time()?;
        let end = match self.clip() {
            Some((start, length)) if length > 0.0 => start + length,
            _ => total,
        };
        Some((end - position).max(0.0))
    }

    pub fn is_paused(&self) -> Option<bool> {
        self.get("paused")?.first()?.as_bool()
    }

    pub fn is_looping(&self) -> Option<bool> {
        self.get("loop")?.first()?.as_bool()
    }

    /// Los cuadros que faltan para que entre el segundo plano. CasparCG solo lo informa
    /// cuando hay un `LOADBG ... AUTO` esperando.
    pub fn frames_left(&self) -> Option<i64> {
        self.get("frames_left")?.first()?.as_i64()
    }

    /// La transición en curso, o la que está preparada si este es el segundo plano.
    pub fn transition(&self) -> Option<TransitionState<'a>> {
        let kind = self.text("transition/type")?;
        Some(TransitionState {
            kind,
            producer: self.text("transition/producer"),
            direction: self.text("transition/direction"),
            frame: self.get("transition/frame").and_then(pair_i64),
        })
    }
}

/// Una transición informada por OSC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransitionState<'a> {
    /// `cut`, `mix`, `push`, `wipe`, `slide`, etc., en minúsculas.
    pub kind: &'a str,
    /// El tipo de productor hacia el que va la transición.
    pub producer: Option<&'a str>,
    pub direction: Option<&'a str>,
    /// `(cuadro actual, cuadros totales)`. Solo viene mientras la transición corre.
    pub frame: Option<(i64, i64)>,
}

fn pair_f64(args: &[OscValue]) -> Option<(f64, f64)> {
    Some((args.first()?.as_f64()?, args.get(1)?.as_f64()?))
}

fn pair_i64(args: &[OscValue]) -> Option<(i64, i64)> {
    Some((args.first()?.as_i64()?, args.get(1)?.as_i64()?))
}

/// La última foto de todos los canales, armada con los paquetes que se le van pasando.
///
/// ```no_run
/// # async fn demo() -> Result<(), Box<dyn std::error::Error>> {
/// use amcp_client::osc::{OscReceiver, OscState};
///
/// let mut receiver = OscReceiver::bind("0.0.0.0:6250").await?;
/// let mut state = OscState::new();
/// loop {
///     let received = receiver.recv().await?;
///     state.apply(&received.packet);
///     if let Some(channel) = state.channel(1) {
///         let foreground = channel.layer(10).foreground();
///         println!("{:?} faltan {:?} s", foreground.file_name(), foreground.remaining());
///     }
/// }
/// # }
/// ```
///
/// Los valores nuevos se ven de inmediato. Lo que desaparece se retira un cuadro
/// después: el estado de un canal puede venir repartido en varios paquetes, y recién
/// al llegar el cuadro siguiente se sabe que el anterior estaba completo.
#[derive(Debug, Clone, Default)]
pub struct OscState {
    channels: BTreeMap<u32, ChannelState>,
    other: BTreeMap<String, Vec<OscValue>>,
}

impl OscState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Incorpora un paquete. Devuelve los canales que traía, sin repetir.
    pub fn apply(&mut self, packet: &OscPacket) -> Vec<u32> {
        let now = Instant::now();
        let mut touched: Vec<u32> = Vec::new();
        let mut stale: Vec<u32> = Vec::new();
        for message in &packet.messages {
            let Some((number, path)) = split_channel(&message.address) else {
                self.other.insert(message.address.clone(), message.args.clone());
                continue;
            };
            if stale.contains(&number) {
                continue;
            }
            let channel = self.channels.entry(number).or_default();
            if !touched.contains(&number) {
                if !channel.begin(packet.time_tag) {
                    stale.push(number);
                    continue;
                }
                channel.updated = Some(now);
                touched.push(number);
            }
            let generation = channel.generation;
            match channel.values.get_mut(path) {
                Some(entry) => {
                    entry.generation = generation;
                    if entry.args != message.args {
                        entry.args.clone_from(&message.args);
                    }
                }
                None => {
                    channel.values.insert(
                        path.to_owned(),
                        Entry {
                            args: message.args.clone(),
                            generation,
                        },
                    );
                }
            }
        }
        touched
    }

    pub fn channel(&self, channel: u32) -> Option<&ChannelState> {
        self.channels.get(&channel)
    }

    /// Los canales conocidos, de menor a mayor.
    pub fn channels(&self) -> impl Iterator<Item = (u32, &ChannelState)> {
        self.channels.iter().map(|(n, c)| (*n, c))
    }

    /// Los valores de una dirección OSC que no pertenece a ningún canal.
    pub fn other(&self, address: &str) -> Option<&[OscValue]> {
        self.other.get(address).map(Vec::as_slice)
    }

    /// Olvida todo. Hay que llamarlo al perder la conexión con el servidor: lo que
    /// quedó guardado ya no describe nada.
    pub fn clear(&mut self) {
        self.channels.clear();
        self.other.clear();
    }
}

impl ChannelState {
    /// Prepara el canal para recibir un paquete con ese contador. Devuelve `false`
    /// si el paquete está atrasado y hay que descartarlo.
    fn begin(&mut self, tag: Option<u64>) -> bool {
        let Some(tag) = tag else { return true };
        match self.tag {
            Some(current) if tag == current => return true,
            Some(current) if tag < current => {
                if current - tag <= REORDER_WINDOW {
                    return false;
                }
                // El servidor reinició: lo guardado es de otra vida.
                self.values.clear();
            }
            _ => {}
        }
        self.tag = Some(tag);
        self.generation += 1;
        // Lo que no vino en el cuadro anterior, que ya está completo, dejó de existir.
        let keep_from = self.generation - 1;
        self.values.retain(|_, e| e.generation >= keep_from);
        true
    }
}

/// Separa `/channel/3/stage/...` en `(3, "stage/...")`.
fn split_channel(address: &str) -> Option<(u32, &str)> {
    let rest = address.strip_prefix("/channel/")?;
    let (number, path) = rest.split_once('/')?;
    Some((number.parse().ok()?, path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::osc::OscMessage;

    fn msg(address: &str, args: Vec<OscValue>) -> OscMessage {
        OscMessage {
            address: address.to_owned(),
            args,
        }
    }

    fn packet(tag: u64, messages: Vec<OscMessage>) -> OscPacket {
        OscPacket {
            time_tag: Some(tag),
            messages,
        }
    }

    fn text(s: &str) -> OscValue {
        OscValue::String(s.to_owned())
    }

    /// Un cuadro como los que manda CasparCG 2.5.1 con un clip corriendo y otro esperando.
    fn playing(tag: u64, position: f32, frames_left: i64) -> OscPacket {
        let p = "/channel/1/stage/layer/10";
        packet(
            tag,
            vec![
                msg("/channel/1/format", vec![text("720p2500")]),
                msg("/channel/1/framerate", vec![OscValue::Int(25), OscValue::Int(1)]),
                msg(&format!("{p}/background/file/name"), vec![text("AMCP TEST 3S")]),
                msg(&format!("{p}/background/producer"), vec![text("transition")]),
                msg(&format!("{p}/background/transition/type"), vec![text("cut")]),
                msg(
                    &format!("{p}/foreground/file/clip"),
                    vec![OscValue::Float(0.0), OscValue::Float(10.0)],
                ),
                msg(&format!("{p}/foreground/file/name"), vec![text("AMCP_TEST_10S")]),
                msg(
                    &format!("{p}/foreground/file/path"),
                    vec![text("/casparcg/media/AMCP_TEST_10S.mp4")],
                ),
                msg(
                    &format!("{p}/foreground/file/time"),
                    vec![OscValue::Float(position), OscValue::Float(10.0)],
                ),
                msg(
                    &format!("{p}/foreground/frames_left"),
                    vec![OscValue::Long(frames_left)],
                ),
                msg(&format!("{p}/foreground/loop"), vec![OscValue::Bool(false)]),
                msg(&format!("{p}/foreground/paused"), vec![OscValue::Bool(false)]),
                msg(&format!("{p}/foreground/producer"), vec![text("ffmpeg")]),
            ],
        )
    }

    #[test]
    fn arma_la_foto_de_un_canal() {
        let mut state = OscState::new();
        assert_eq!(state.apply(&playing(100, 2.5, 187)), vec![1]);
        let channel = state.channel(1).unwrap();
        assert_eq!(channel.format(), Some("720p2500"));
        assert_eq!(channel.framerate(), Some((25, 1)));
        assert_eq!(channel.layers(), vec![10]);
        assert_eq!(channel.time_tag(), Some(100));
        assert!(channel.updated().is_some());

        let layer = channel.layer(10);
        assert!(layer.exists());
        let fg = layer.foreground();
        assert_eq!(fg.producer(), Some("ffmpeg"));
        assert!(!fg.is_empty());
        assert_eq!(fg.file_name(), Some("AMCP_TEST_10S"));
        assert_eq!(fg.file_path(), Some("/casparcg/media/AMCP_TEST_10S.mp4"));
        assert_eq!(fg.time(), Some((2.5, 10.0)));
        assert_eq!(fg.clip(), Some((0.0, 10.0)));
        assert_eq!(fg.remaining(), Some(7.5));
        assert_eq!(fg.is_paused(), Some(false));
        assert_eq!(fg.is_looping(), Some(false));
        assert_eq!(fg.frames_left(), Some(187));
        assert_eq!(fg.transition(), None);

        let bg = layer.background();
        assert_eq!(bg.file_name(), Some("AMCP TEST 3S"));
        let transition = bg.transition().unwrap();
        assert_eq!(transition.kind, "cut");
        assert_eq!(transition.frame, None);

        assert!(!channel.layer(11).exists());
        assert!(channel.layer(11).foreground().is_empty());
        assert!(state.channel(2).is_none());
    }

    #[test]
    fn lo_que_deja_de_venir_se_retira_un_cuadro_despues() {
        let mut state = OscState::new();
        state.apply(&playing(100, 2.5, 187));
        // El cuadro siguiente ya no trae la capa.
        let empty = |tag| {
            packet(
                tag,
                vec![
                    msg("/channel/1/format", vec![text("720p2500")]),
                    msg("/channel/1/framerate", vec![OscValue::Int(25), OscValue::Int(1)]),
                ],
            )
        };
        state.apply(&empty(102));
        // Todavía no se sabe si el cuadro 102 terminó de llegar.
        assert_eq!(state.channel(1).unwrap().layers(), vec![10]);
        state.apply(&empty(104));
        assert!(state.channel(1).unwrap().layers().is_empty());
        assert_eq!(state.channel(1).unwrap().format(), Some("720p2500"));
    }

    #[test]
    fn un_estado_repartido_en_varios_paquetes_no_pierde_nada() {
        let mut state = OscState::new();
        let first = |tag| packet(tag, vec![msg("/channel/1/format", vec![text("720p2500")])]);
        let second = |tag| {
            packet(
                tag,
                vec![msg(
                    "/channel/1/stage/layer/20/foreground/producer",
                    vec![text("image")],
                )],
            )
        };
        for tag in [10, 12, 14, 16] {
            state.apply(&first(tag));
            assert!(
                tag == 10 || state.channel(1).unwrap().layer(20).exists(),
                "se perdió la capa en {tag}"
            );
            state.apply(&second(tag));
            assert_eq!(state.channel(1).unwrap().format(), Some("720p2500"));
            assert!(state.channel(1).unwrap().layer(20).exists());
        }
    }

    #[test]
    fn los_valores_nuevos_se_ven_de_inmediato() {
        let mut state = OscState::new();
        state.apply(&playing(100, 2.5, 187));
        state.apply(&playing(102, 2.54, 186));
        let fg = state.channel(1).unwrap().layer(10).foreground();
        assert_eq!(fg.frames_left(), Some(186));
        assert!((fg.time().unwrap().0 - 2.54).abs() < 1e-6);
    }

    #[test]
    fn cada_canal_lleva_su_propia_cuenta() {
        let mut state = OscState::new();
        state.apply(&playing(100, 2.5, 187));
        let other = |tag| packet(tag, vec![msg("/channel/2/format", vec![text("1080i5000")])]);
        // Los contadores de los dos canales se intercalan; el canal 2 no borra al 1.
        for tag in [101, 103, 105, 107] {
            assert_eq!(state.apply(&other(tag)), vec![2]);
        }
        assert_eq!(state.channel(1).unwrap().layers(), vec![10]);
        assert_eq!(state.channel(2).unwrap().format(), Some("1080i5000"));
        assert_eq!(state.channels().map(|(n, _)| n).collect::<Vec<_>>(), vec![1, 2]);
    }

    #[test]
    fn descarta_paquetes_atrasados() {
        let mut state = OscState::new();
        state.apply(&playing(100, 2.5, 187));
        assert!(state.apply(&playing(98, 2.42, 189)).is_empty());
        assert_eq!(
            state.channel(1).unwrap().layer(10).foreground().frames_left(),
            Some(187)
        );
        assert_eq!(state.channel(1).unwrap().time_tag(), Some(100));
    }

    #[test]
    fn un_contador_que_vuelve_a_cero_es_un_servidor_reiniciado() {
        let mut state = OscState::new();
        state.apply(&playing(50_000, 2.5, 187));
        let fresh = packet(3, vec![msg("/channel/1/format", vec![text("1080p5000")])]);
        assert_eq!(state.apply(&fresh), vec![1]);
        let channel = state.channel(1).unwrap();
        assert_eq!(channel.format(), Some("1080p5000"));
        assert!(channel.layers().is_empty());
    }

    #[test]
    fn transicion_en_curso() {
        let p = "/channel/2/stage/layer/5/foreground";
        let mut state = OscState::new();
        state.apply(&packet(
            7,
            vec![
                msg(
                    &format!("{p}/file/path"),
                    vec![text("/casparcg/media/AMCP_TEST_STILL.png")],
                ),
                msg(&format!("{p}/paused"), vec![OscValue::Bool(false)]),
                msg(&format!("{p}/producer"), vec![text("transition")]),
                msg(&format!("{p}/transition/direction"), vec![text("from_left")]),
                msg(
                    &format!("{p}/transition/frame"),
                    vec![OscValue::Int(11), OscValue::Int(50)],
                ),
                msg(&format!("{p}/transition/producer"), vec![text("image")]),
                msg(&format!("{p}/transition/type"), vec![text("mix")]),
            ],
        ));
        let fg = state.channel(2).unwrap().layer(5).foreground();
        assert_eq!(fg.producer(), Some("transition"));
        assert_eq!(fg.file_name(), None);
        assert_eq!(fg.time(), None);
        assert_eq!(fg.remaining(), None);
        assert_eq!(
            fg.transition(),
            Some(TransitionState {
                kind: "mix",
                producer: Some("image"),
                direction: Some("from_left"),
                frame: Some((11, 50))
            })
        );
    }

    #[test]
    fn tramo_con_entrada_y_largo() {
        // PLAY ... SEEK 50 LENGTH 100 a 25 cuadros: tramo de 2 s a 6 s en un archivo de 10 s.
        let p = "/channel/2/stage/layer/5/foreground";
        let mut state = OscState::new();
        state.apply(&packet(
            1,
            vec![
                msg(
                    &format!("{p}/file/clip"),
                    vec![OscValue::Float(2.0), OscValue::Float(4.0)],
                ),
                msg(
                    &format!("{p}/file/time"),
                    vec![OscValue::Float(2.88), OscValue::Float(10.0)],
                ),
            ],
        ));
        let remaining = state.channel(2).unwrap().layer(5).foreground().remaining().unwrap();
        assert!((remaining - 3.12).abs() < 1e-5, "{remaining}");
    }

    #[test]
    fn mensajes_sueltos_y_direcciones_ajenas() {
        let mut state = OscState::new();
        let loose = OscPacket {
            time_tag: None,
            messages: vec![msg("/channel/4/format", vec![text("PAL")])],
        };
        assert_eq!(state.apply(&loose), vec![4]);
        assert_eq!(state.channel(4).unwrap().format(), Some("PAL"));
        assert_eq!(state.channel(4).unwrap().time_tag(), None);

        let foreign = packet(
            1,
            vec![msg("/otra/cosa", vec![OscValue::Int(1)]), msg("/channel/x/y", vec![])],
        );
        assert!(state.apply(&foreign).is_empty());
        assert_eq!(state.other("/otra/cosa"), Some(&[OscValue::Int(1)][..]));

        state.clear();
        assert!(state.channel(4).is_none());
        assert!(state.other("/otra/cosa").is_none());
    }

    #[test]
    fn varias_capas_ordenadas() {
        let mut state = OscState::new();
        state.apply(&packet(
            1,
            vec![
                msg("/channel/1/stage/layer/10/foreground/producer", vec![text("ffmpeg")]),
                msg("/channel/1/stage/layer/10/background/producer", vec![text("empty")]),
                msg("/channel/1/stage/layer/100/foreground/producer", vec![text("image")]),
                msg("/channel/1/stage/layer/20/foreground/producer", vec![text("empty")]),
                msg("/channel/1/zzz", vec![]),
            ],
        ));
        let channel = state.channel(1).unwrap();
        assert_eq!(channel.layers(), vec![10, 20, 100]);
        assert!(channel.layer(20).exists());
        assert!(channel.layer(20).foreground().is_empty());
        assert_eq!(channel.iter().count(), 5);
    }
}
