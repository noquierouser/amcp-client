//! El protocolo AMCP visto como texto: respuestas, códigos y el decodificador.
//!
//! Este módulo no hace red ni usa tiempo. Recibe bytes y entrega mensajes, para que
//! todo lo que puede fallar al leer una respuesta se pueda probar sin un servidor.

use std::collections::VecDeque;

/// Tope de bytes acumulados sin encontrar un fin de línea. Evita que un servidor
/// que manda basura sin `\r\n` haga crecer la memoria sin límite.
const MAX_PENDING_BYTES: usize = 16 * 1024 * 1024;

/// Familia a la que pertenece un código de respuesta.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResponseKind {
    /// 1xx: información sobre un evento.
    Info,
    /// 2xx: el comando se ejecutó.
    Ok,
    /// 4xx: el comando está mal o pide algo que no existe.
    ClientError,
    /// 5xx: el servidor no pudo ejecutar el comando.
    ServerError,
    /// Cualquier otro código.
    Unknown,
}

impl ResponseKind {
    pub fn from_code(code: u16) -> Self {
        match code {
            100..=199 => Self::Info,
            200..=299 => Self::Ok,
            400..=499 => Self::ClientError,
            500..=599 => Self::ServerError,
            _ => Self::Unknown,
        }
    }
}

/// Descripción de un código de respuesta conocido.
///
/// La tabla es la de `casparcg-connection`, más el código 504 que CasparCG 2.5
/// manda cuando su cola de comandos está llena.
pub fn status_message(code: u16) -> Option<&'static str> {
    Some(match code {
        100 => "Information about an event.",
        101 => "Information about an event. A line of data is being returned.",
        200 => "The command has been executed and several lines of data are being returned",
        201 => "The command has been executed and data is being returned.",
        202 => "The command has been executed.",
        400 => "Command not understood and data is being returned.",
        401 => "Illegal video_channel",
        402 => "Parameter missing",
        403 => "Illegal parameter",
        404 => "Media file not found",
        500 => "Internal server error",
        501 => "Internal server error",
        502 => "Media file unreadable",
        503 => "Access error",
        504 => "Command queue overflow",
        _ => return None,
    })
}

/// Una respuesta de CasparCG tal como llegó, sin interpretar sus datos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawResponse {
    /// Identificador del pedido (`RES <id> ...`), si la respuesta lo trae.
    pub req_id: Option<String>,
    /// Código de tres cifras.
    pub code: u16,
    /// Texto que sigue al código, por ejemplo `PLAY OK` o `QUEUE OVERFLOW`.
    pub text: String,
    /// Líneas de datos. Vacío en las respuestas que no traen datos.
    pub data: Vec<String>,
}

impl RawResponse {
    pub fn kind(&self) -> ResponseKind {
        ResponseKind::from_code(self.code)
    }

    /// Nombre del comando al que responde, cuando el servidor lo incluye.
    ///
    /// Es el texto sin la palabra final `OK`, `ERROR` o `FAILED`: para
    /// `202 INFO CONFIG OK` es `INFO CONFIG`. Algunas respuestas no nombran
    /// el comando (`400 ERROR`) o no terminan en esas palabras (`504 QUEUE OVERFLOW`).
    pub fn action(&self) -> Option<&str> {
        let text = self.text.trim();
        for word in ["OK", "ERROR", "FAILED"] {
            if text == word {
                return None;
            }
            if let Some(action) = text.strip_suffix(word) {
                if let Some(action) = action.strip_suffix(' ') {
                    let action = action.trim();
                    return (!action.is_empty()).then_some(action);
                }
            }
        }
        None
    }

    pub fn message(&self) -> Option<&'static str> {
        status_message(self.code)
    }
}

/// Un mensaje completo recibido del servidor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Incoming {
    /// Respuesta a `PING`. Lleva el texto que el servidor repite después de `PONG`.
    Pong(String),
    /// Respuesta a un comando.
    Response(RawResponse),
    /// Línea que no es una respuesta reconocible. Se entrega para poder registrarla.
    Unrecognized(String),
}

/// Parte una línea de estado en identificador, código y texto.
///
/// Acepta `RES <id> 202 PLAY OK`, `202 PLAY OK`, `400 ERROR` y también formas
/// que CasparCG 2.5 manda de verdad y que no terminan en `OK`, `ERROR` o `FAILED`,
/// como `504 QUEUE OVERFLOW`, `403 OSC SUBSCRIBE BAD PORT` o `402  ERROR`.
pub fn parse_status_line(line: &str) -> Option<(Option<String>, u16, String)> {
    let (req_id, rest) = match line.strip_prefix("RES ") {
        Some(rest) => {
            let (id, rest) = rest.split_once(' ')?;
            if id.is_empty() {
                return None;
            }
            (Some(id.to_owned()), rest)
        }
        None => (None, line),
    };

    let digits = rest.get(..3)?;
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let text = match rest.get(3..)? {
        "" => "",
        tail => tail.strip_prefix(' ')?,
    };
    let code = digits.parse().ok()?;
    Some((req_id, code, text.trim().to_owned()))
}

/// Convierte el flujo de bytes de la conexión en mensajes completos.
///
/// Las respuestas pueden llegar partidas en cualquier punto, incluso en medio de un
/// carácter de varios bytes, o varias juntas en un mismo paquete. El decodificador
/// guarda lo incompleto hasta que llegue el resto.
///
/// El único separador de línea es `\r\n`. Un `\n` suelto es parte de la línea: así
/// llega el XML de `INFO`, que ocupa varias líneas de texto dentro de una sola
/// línea del protocolo.
#[derive(Debug, Default)]
pub struct Decoder {
    pending: Vec<u8>,
    lines: VecDeque<String>,
}

impl Decoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Descarta lo que quedó a medias. Se usa al perder o recuperar la conexión,
    /// porque una respuesta cortada ya no se va a completar.
    pub fn reset(&mut self) {
        self.pending.clear();
        self.lines.clear();
    }

    /// Indica si quedó una respuesta a medio recibir.
    pub fn has_partial(&self) -> bool {
        !self.pending.is_empty() || !self.lines.is_empty()
    }

    /// Agrega bytes recién leídos y devuelve los mensajes que quedaron completos.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Incoming> {
        // Solo hace falta buscar el separador desde un byte antes de lo nuevo,
        // por si el `\r` había llegado en el paquete anterior.
        let mut search_from = self.pending.len().saturating_sub(1);
        self.pending.extend_from_slice(bytes);

        let mut consumed = 0;
        while let Some(pos) = find_crlf(&self.pending, search_from.max(consumed)) {
            let line = String::from_utf8_lossy(&self.pending[consumed..pos]).into_owned();
            self.lines.push_back(line);
            consumed = pos + 2;
            search_from = consumed;
        }
        self.pending.drain(..consumed);

        let mut out = Vec::new();
        if self.pending.len() > MAX_PENDING_BYTES {
            self.pending.clear();
            out.push(Incoming::Unrecognized(
                "se descartó una línea sin terminar que superó el tamaño máximo".to_owned(),
            ));
        }
        self.drain_messages(&mut out);
        out
    }

    fn drain_messages(&mut self, out: &mut Vec<Incoming>) {
        while let Some(line) = self.lines.front() {
            if line == "PONG" {
                self.lines.pop_front();
                out.push(Incoming::Pong(String::new()));
                continue;
            }
            if let Some(rest) = line.strip_prefix("PONG ") {
                let rest = rest.to_owned();
                self.lines.pop_front();
                out.push(Incoming::Pong(rest));
                continue;
            }

            let Some((req_id, code, text)) = parse_status_line(line) else {
                let line = self.lines.pop_front().unwrap_or_default();
                // Las líneas vacías sueltas no aportan nada.
                if !line.is_empty() {
                    out.push(Incoming::Unrecognized(line));
                }
                continue;
            };

            let data = match code {
                // Varias líneas de datos, terminadas por una línea vacía.
                200 => {
                    let Some(end) = self.lines.iter().skip(1).position(String::is_empty) else {
                        return; // Falta el final: se espera más.
                    };
                    self.lines.pop_front();
                    let data: Vec<String> = self.lines.drain(..end).collect();
                    self.lines.pop_front(); // la línea vacía
                    data
                }
                // Una sola línea de datos.
                201 | 400 => {
                    if self.lines.len() < 2 {
                        return; // Falta la línea de datos: se espera más.
                    }
                    self.lines.pop_front();
                    vec![self.lines.pop_front().unwrap_or_default()]
                }
                _ => {
                    self.lines.pop_front();
                    Vec::new()
                }
            };

            out.push(Incoming::Response(RawResponse {
                req_id,
                code,
                text,
                data,
            }));
        }
    }
}

fn find_crlf(haystack: &[u8], from: usize) -> Option<usize> {
    haystack
        .get(from..)?
        .windows(2)
        .position(|pair| pair == b"\r\n")
        .map(|pos| pos + from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(req_id: Option<&str>, code: u16, text: &str, data: &[&str]) -> Incoming {
        Incoming::Response(RawResponse {
            req_id: req_id.map(str::to_owned),
            code,
            text: text.to_owned(),
            data: data.iter().map(|s| (*s).to_owned()).collect(),
        })
    }

    #[test]
    fn linea_de_estado_con_y_sin_identificador() {
        assert_eq!(
            parse_status_line("RES abc 202 PLAY OK"),
            Some((Some("abc".into()), 202, "PLAY OK".into()))
        );
        assert_eq!(parse_status_line("202 PLAY OK"), Some((None, 202, "PLAY OK".into())));
        assert_eq!(parse_status_line("400 ERROR"), Some((None, 400, "ERROR".into())));
        assert_eq!(parse_status_line("500 FAILED"), Some((None, 500, "FAILED".into())));
    }

    #[test]
    fn linea_de_estado_con_formas_reales_de_casparcg_2_5() {
        // Vistas en un CasparCG 2.5.1 real o en su código.
        assert_eq!(
            parse_status_line("RES r9 403 OSC SUBSCRIBE BAD PORT"),
            Some((Some("r9".into()), 403, "OSC SUBSCRIBE BAD PORT".into()))
        );
        assert_eq!(parse_status_line("402  ERROR"), Some((None, 402, "ERROR".into())));
        assert_eq!(
            parse_status_line("RES x 504 QUEUE OVERFLOW"),
            Some((Some("x".into()), 504, "QUEUE OVERFLOW".into()))
        );
        assert_eq!(
            parse_status_line("202 COMMIT PARTIAL"),
            Some((None, 202, "COMMIT PARTIAL".into()))
        );
    }

    #[test]
    fn lineas_que_no_son_de_estado() {
        for line in [
            "",
            "PONG",
            "hola",
            "20 OK",
            "2020 OK",
            "202OK",
            "RES 202 OK",
            "RES  202 OK",
            "<?xml",
        ] {
            assert_eq!(parse_status_line(line), None, "{line:?}");
        }
        // Un nombre de clip que parte con tres cifras se confundiría con un estado
        // solo si estuviera fuera de un bloque de datos; dentro del bloque no se analiza.
        assert!(parse_status_line("100 AÑOS").is_some());
    }

    #[test]
    fn accion_de_la_respuesta() {
        let r = |text: &str| RawResponse {
            req_id: None,
            code: 202,
            text: text.into(),
            data: vec![],
        };
        assert_eq!(r("PLAY OK").action(), Some("PLAY"));
        assert_eq!(r("INFO CONFIG OK").action(), Some("INFO CONFIG"));
        assert_eq!(r("CINF FAILED").action(), Some("CINF"));
        assert_eq!(r("ERROR").action(), None);
        assert_eq!(r("QUEUE OVERFLOW").action(), None);
        assert_eq!(r("LOOK").action(), None);
    }

    #[test]
    fn respuesta_completa_sin_datos() {
        let mut d = Decoder::new();
        assert_eq!(
            d.feed(b"RES cmd1 202 PLAY OK\r\n"),
            vec![response(Some("cmd1"), 202, "PLAY OK", &[])]
        );
        assert!(!d.has_partial());
    }

    #[test]
    fn respuesta_de_una_linea_de_datos() {
        let mut d = Decoder::new();
        assert_eq!(
            d.feed(b"RES v 201 VERSION OK\r\n2.5.1 N/A Stable\r\n"),
            vec![response(Some("v"), 201, "VERSION OK", &["2.5.1 N/A Stable"])]
        );
    }

    #[test]
    fn respuesta_de_varias_lineas() {
        let mut d = Decoder::new();
        assert_eq!(
            d.feed(b"RES i 200 INFO OK\r\n1 720p2500 PLAYING\r\n2 720p2500 PLAYING\r\n\r\n"),
            vec![response(
                Some("i"),
                200,
                "INFO OK",
                &["1 720p2500 PLAYING", "2 720p2500 PLAYING"]
            )]
        );
        assert!(!d.has_partial());
    }

    #[test]
    fn lista_vacia() {
        let mut d = Decoder::new();
        assert_eq!(d.feed(b"200 CLS OK\r\n\r\n"), vec![response(None, 200, "CLS OK", &[])]);
    }

    #[test]
    fn error_400_trae_el_comando_rechazado() {
        let mut d = Decoder::new();
        assert_eq!(
            d.feed(b"RES r4 400 ERROR\r\nREQ r4 FOO BAR\r\n"),
            vec![response(Some("r4"), 400, "ERROR", &["REQ r4 FOO BAR"])]
        );
    }

    #[test]
    fn xml_de_varias_lineas_es_un_solo_dato() {
        // Así responde `INFO 1` en CasparCG 2.5.1: el XML usa `\n` y termina en `\n\r\n`.
        let xml = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<channel>\n   <format>720p2500</format>\n</channel>\n";
        let wire = format!("RES x 201 INFO OK\r\n{xml}\r\n");
        let mut d = Decoder::new();
        assert_eq!(
            d.feed(wire.as_bytes()),
            vec![response(Some("x"), 201, "INFO OK", &[xml])]
        );
    }

    #[test]
    fn respuesta_fragmentada_byte_a_byte() {
        let wire = "RES a 200 CLS OK\r\n\"Ñandú\"  MOVIE  1 20260101000000 25 1/25\r\n\r\nRES b 202 PLAY OK\r\n";
        let mut d = Decoder::new();
        let mut got = Vec::new();
        for byte in wire.as_bytes() {
            got.extend(d.feed(std::slice::from_ref(byte)));
        }
        assert_eq!(
            got,
            vec![
                response(
                    Some("a"),
                    200,
                    "CLS OK",
                    &["\"Ñandú\"  MOVIE  1 20260101000000 25 1/25"]
                ),
                response(Some("b"), 202, "PLAY OK", &[]),
            ]
        );
        assert!(!d.has_partial());
    }

    #[test]
    fn fragmentada_en_todos_los_puntos_de_corte() {
        let wire =
            "PONG abc\r\nRES a 201 VERSION OK\r\n2.5.1\r\nRES b 200 INFO OK\r\n1 PAL PLAYING\r\n\r\n202 STOP OK\r\n";
        let mut whole = Decoder::new();
        let expected = whole.feed(wire.as_bytes());
        assert_eq!(expected.len(), 4);
        for cut in 0..=wire.len() {
            let mut d = Decoder::new();
            let mut got = d.feed(&wire.as_bytes()[..cut]);
            got.extend(d.feed(&wire.as_bytes()[cut..]));
            assert_eq!(got, expected, "corte en {cut}");
        }
    }

    #[test]
    fn varias_respuestas_en_un_paquete() {
        let mut d = Decoder::new();
        let got = d.feed(b"RES 1 202 PLAY OK\r\nRES 2 404 PLAY FAILED\r\nRES 3 202 STOP OK\r\n");
        assert_eq!(
            got,
            vec![
                response(Some("1"), 202, "PLAY OK", &[]),
                response(Some("2"), 404, "PLAY FAILED", &[]),
                response(Some("3"), 202, "STOP OK", &[]),
            ]
        );
    }

    #[test]
    fn espera_el_final_de_una_lista() {
        let mut d = Decoder::new();
        assert_eq!(d.feed(b"200 CLS OK\r\n\"A\"  MOVIE\r\n"), vec![]);
        assert!(d.has_partial());
        assert_eq!(d.feed(b"\"B\"  MOVIE\r\n"), vec![]);
        assert_eq!(
            d.feed(b"\r\n"),
            vec![response(None, 200, "CLS OK", &["\"A\"  MOVIE", "\"B\"  MOVIE"])]
        );
    }

    #[test]
    fn espera_la_linea_de_datos() {
        let mut d = Decoder::new();
        assert_eq!(d.feed(b"201 VERSION OK\r\n"), vec![]);
        assert_eq!(d.feed(b"2.5.1\r"), vec![]);
        assert_eq!(d.feed(b"\n"), vec![response(None, 201, "VERSION OK", &["2.5.1"])]);
    }

    #[test]
    fn un_dato_que_parece_estado_no_corta_la_lista() {
        // Un clip llamado `202 PLAY OK` dentro de un CLS es un dato, no una respuesta.
        let mut d = Decoder::new();
        assert_eq!(
            d.feed(b"200 CLS OK\r\n202 PLAY OK\r\n\r\n"),
            vec![response(None, 200, "CLS OK", &["202 PLAY OK"])]
        );
    }

    #[test]
    fn pong_con_y_sin_texto() {
        let mut d = Decoder::new();
        assert_eq!(
            d.feed(b"PONG\r\nPONG abc def\r\n"),
            vec![Incoming::Pong(String::new()), Incoming::Pong("abc def".into())]
        );
    }

    #[test]
    fn pong_entre_respuestas() {
        let mut d = Decoder::new();
        assert_eq!(
            d.feed(b"RES 1 202 PLAY OK\r\nPONG k1\r\nRES 2 202 STOP OK\r\n"),
            vec![
                response(Some("1"), 202, "PLAY OK", &[]),
                Incoming::Pong("k1".into()),
                response(Some("2"), 202, "STOP OK", &[]),
            ]
        );
    }

    #[test]
    fn linea_desconocida_se_entrega_y_no_frena_lo_siguiente() {
        let mut d = Decoder::new();
        assert_eq!(
            d.feed(b"basura\r\n\r\nRES 1 202 PLAY OK\r\n"),
            vec![
                Incoming::Unrecognized("basura".into()),
                response(Some("1"), 202, "PLAY OK", &[])
            ]
        );
    }

    #[test]
    fn reset_descarta_lo_incompleto() {
        let mut d = Decoder::new();
        assert_eq!(d.feed(b"RES 1 200 CLS OK\r\n\"A\"\r\n\"B"), vec![]);
        d.reset();
        assert!(!d.has_partial());
        assert_eq!(
            d.feed(b"RES 2 202 PLAY OK\r\n"),
            vec![response(Some("2"), 202, "PLAY OK", &[])]
        );
    }

    #[test]
    fn utf8_invalido_no_rompe() {
        let mut d = Decoder::new();
        let got = d.feed(b"201 CINF OK\r\n\"\xff\xfe\"  MOVIE\r\n");
        assert_eq!(got.len(), 1);
    }

    #[test]
    fn un_salto_de_linea_suelto_no_termina_la_linea() {
        let mut d = Decoder::new();
        assert_eq!(d.feed(b"202 PLAY OK\n"), vec![]);
        assert_eq!(d.feed(b"\r\n"), vec![response(None, 202, "PLAY OK", &[])]);
    }
}
