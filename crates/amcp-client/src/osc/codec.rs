//! Lectura de paquetes OSC 1.0, sin red.
//!
//! Está escrita a partir de la especificación pública de Open Sound Control 1.0.
//! Solo lee: CasparCG manda su estado por OSC y no recibe nada por esa vía.

use std::fmt;

/// Un valor de un mensaje OSC.
///
/// CasparCG 2.5 solo usa `Bool`, `Int`, `Long`, `Float` y `String`. Los demás tipos
/// de la especificación se leen igual, para no fallar ante otro emisor.
#[derive(Debug, Clone, PartialEq)]
pub enum OscValue {
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    String(String),
    Blob(Vec<u8>),
    Bool(bool),
    /// Marca de tiempo de 64 bits, en formato NTP.
    Time(u64),
    Char(char),
    /// Color RGBA, un byte por componente.
    Color([u8; 4]),
    Midi([u8; 4]),
    Nil,
    Impulse,
}

impl OscValue {
    /// El valor como número, si es numérico. `Long` puede perder precisión sobre 2^53.
    pub fn as_f64(&self) -> Option<f64> {
        match *self {
            OscValue::Int(v) => Some(f64::from(v)),
            OscValue::Long(v) => Some(v as f64),
            OscValue::Float(v) => Some(f64::from(v)),
            OscValue::Double(v) => Some(v),
            _ => None,
        }
    }

    /// El valor como entero, si es `Int` o `Long`.
    pub fn as_i64(&self) -> Option<i64> {
        match *self {
            OscValue::Int(v) => Some(i64::from(v)),
            OscValue::Long(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match *self {
            OscValue::Bool(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            OscValue::String(v) => Some(v),
            _ => None,
        }
    }
}

/// Un mensaje OSC: una dirección con forma de ruta y sus valores.
#[derive(Debug, Clone, PartialEq)]
pub struct OscMessage {
    pub address: String,
    pub args: Vec<OscValue>,
}

/// Un paquete OSC ya leído. Los lotes (`#bundle`), incluso anidados, quedan aplanados
/// en una sola lista de mensajes, en el orden en que venían.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OscPacket {
    /// La marca de tiempo del lote exterior; `None` si el paquete era un mensaje suelto.
    ///
    /// CasparCG no manda aquí una hora: manda un contador que sube en uno con cada
    /// estado publicado, y que parte de cero cuando el servidor arranca.
    pub time_tag: Option<u64>,
    pub messages: Vec<OscMessage>,
}

/// Por qué no se pudo leer un paquete OSC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OscError {
    /// El paquete termina antes de lo que su contenido anuncia.
    Truncated,
    /// Un texto no tiene terminador o no es UTF-8 válido.
    BadString,
    /// El paquete no empieza con `/` ni con `#bundle`.
    BadStart,
    /// Falta la lista de tipos (la que empieza con una coma).
    MissingTypeTags,
    /// Hay un tipo de valor que no existe en OSC 1.0.
    UnknownType(char),
    /// Un tamaño declarado es negativo o no es múltiplo de cuatro.
    BadSize,
    /// Los lotes están anidados a demasiada profundidad.
    TooDeep,
}

impl fmt::Display for OscError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OscError::Truncated => f.write_str("paquete OSC truncado"),
            OscError::BadString => f.write_str("texto OSC sin terminador o que no es UTF-8"),
            OscError::BadStart => f.write_str("el paquete OSC no empieza con `/` ni con `#bundle`"),
            OscError::MissingTypeTags => f.write_str("mensaje OSC sin lista de tipos"),
            OscError::UnknownType(c) => write!(f, "tipo OSC desconocido: {c:?}"),
            OscError::BadSize => f.write_str("tamaño inválido dentro del paquete OSC"),
            OscError::TooDeep => f.write_str("lotes OSC anidados a demasiada profundidad"),
        }
    }
}

impl std::error::Error for OscError {}

const MAX_DEPTH: usize = 8;

/// Lee un paquete OSC completo (el contenido de un datagrama UDP).
pub fn decode(bytes: &[u8]) -> Result<OscPacket, OscError> {
    let mut packet = OscPacket::default();
    if bytes.starts_with(b"#bundle\0") {
        packet.time_tag = Some(Reader::new(&bytes[8..]).u64()?);
    }
    decode_into(bytes, &mut packet.messages, 0)?;
    Ok(packet)
}

fn decode_into(bytes: &[u8], out: &mut Vec<OscMessage>, depth: usize) -> Result<(), OscError> {
    if depth > MAX_DEPTH {
        return Err(OscError::TooDeep);
    }
    if bytes.starts_with(b"#bundle\0") {
        let mut r = Reader::new(&bytes[8..]);
        r.u64()?;
        while !r.is_empty() {
            let size = r.i32()?;
            if size < 0 || size % 4 != 0 {
                return Err(OscError::BadSize);
            }
            let element = r.take(size as usize)?;
            decode_into(element, out, depth + 1)?;
        }
        Ok(())
    } else if bytes.first() == Some(&b'/') {
        out.push(decode_message(bytes)?);
        Ok(())
    } else if bytes.is_empty() {
        Err(OscError::Truncated)
    } else {
        Err(OscError::BadStart)
    }
}

fn decode_message(bytes: &[u8]) -> Result<OscMessage, OscError> {
    let mut r = Reader::new(bytes);
    let address = r.string()?.to_owned();
    if r.is_empty() {
        // Emisores antiguos omiten la lista de tipos cuando no hay valores.
        return Ok(OscMessage {
            address,
            args: Vec::new(),
        });
    }
    let tags = r.string()?;
    let Some(tags) = tags.strip_prefix(',') else {
        return Err(OscError::MissingTypeTags);
    };
    let mut args = Vec::with_capacity(tags.len());
    for tag in tags.chars() {
        let value = match tag {
            'i' => OscValue::Int(r.i32()?),
            'h' => OscValue::Long(r.u64()? as i64),
            'f' => OscValue::Float(f32::from_bits(r.u32()?)),
            'd' => OscValue::Double(f64::from_bits(r.u64()?)),
            's' | 'S' => OscValue::String(r.string()?.to_owned()),
            'b' => {
                let size = r.i32()?;
                if size < 0 {
                    return Err(OscError::BadSize);
                }
                let size = size as usize;
                let padded = size.checked_add(3).ok_or(OscError::BadSize)? & !3;
                let data = r.take(padded.min(r.remaining().max(size)))?;
                if data.len() < size {
                    return Err(OscError::Truncated);
                }
                OscValue::Blob(data[..size].to_vec())
            }
            'T' => OscValue::Bool(true),
            'F' => OscValue::Bool(false),
            'N' => OscValue::Nil,
            'I' => OscValue::Impulse,
            't' => OscValue::Time(r.u64()?),
            'c' => OscValue::Char(char::from_u32(r.u32()?).unwrap_or(char::REPLACEMENT_CHARACTER)),
            'r' => OscValue::Color(r.four()?),
            'm' => OscValue::Midi(r.four()?),
            other => return Err(OscError::UnknownType(other)),
        };
        args.push(value);
    }
    Ok(OscMessage { address, args })
}

struct Reader<'a> {
    bytes: &'a [u8],
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Reader { bytes }
    }

    fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    fn remaining(&self) -> usize {
        self.bytes.len()
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], OscError> {
        if self.bytes.len() < n {
            return Err(OscError::Truncated);
        }
        let (head, tail) = self.bytes.split_at(n);
        self.bytes = tail;
        Ok(head)
    }

    fn four(&mut self) -> Result<[u8; 4], OscError> {
        let b = self.take(4)?;
        Ok([b[0], b[1], b[2], b[3]])
    }

    fn u32(&mut self) -> Result<u32, OscError> {
        Ok(u32::from_be_bytes(self.four()?))
    }

    fn i32(&mut self) -> Result<i32, OscError> {
        Ok(i32::from_be_bytes(self.four()?))
    }

    fn u64(&mut self) -> Result<u64, OscError> {
        let b = self.take(8)?;
        Ok(u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
    }

    /// Un texto OSC: termina en un byte cero y se rellena con ceros hasta un múltiplo de cuatro.
    fn string(&mut self) -> Result<&'a str, OscError> {
        let end = self.bytes.iter().position(|&b| b == 0).ok_or(OscError::BadString)?;
        let text = std::str::from_utf8(&self.bytes[..end]).map_err(|_| OscError::BadString)?;
        let padded = (end + 4) & !3;
        // Se tolera que el último texto del paquete venga sin todo su relleno.
        self.bytes = &self.bytes[padded.min(self.bytes.len())..];
        Ok(text)
    }
}

/// Escritura de paquetes OSC, solo para armar pruebas.
#[cfg(any(test, feature = "mock-server"))]
pub mod encode {
    use super::{OscMessage, OscValue};

    fn string(out: &mut Vec<u8>, text: &str) {
        out.extend_from_slice(text.as_bytes());
        out.push(0);
        while out.len() % 4 != 0 {
            out.push(0);
        }
    }

    /// Un mensaje OSC en bytes.
    pub fn message(message: &OscMessage) -> Vec<u8> {
        let mut out = Vec::new();
        string(&mut out, &message.address);
        let mut tags = String::from(",");
        for arg in &message.args {
            tags.push(match arg {
                OscValue::Int(_) => 'i',
                OscValue::Long(_) => 'h',
                OscValue::Float(_) => 'f',
                OscValue::Double(_) => 'd',
                OscValue::String(_) => 's',
                OscValue::Blob(_) => 'b',
                OscValue::Bool(true) => 'T',
                OscValue::Bool(false) => 'F',
                OscValue::Time(_) => 't',
                OscValue::Char(_) => 'c',
                OscValue::Color(_) => 'r',
                OscValue::Midi(_) => 'm',
                OscValue::Nil => 'N',
                OscValue::Impulse => 'I',
            });
        }
        string(&mut out, &tags);
        for arg in &message.args {
            match arg {
                OscValue::Int(v) => out.extend_from_slice(&v.to_be_bytes()),
                OscValue::Long(v) => out.extend_from_slice(&v.to_be_bytes()),
                OscValue::Float(v) => out.extend_from_slice(&v.to_be_bytes()),
                OscValue::Double(v) => out.extend_from_slice(&v.to_be_bytes()),
                OscValue::String(v) => string(&mut out, v),
                OscValue::Blob(v) => {
                    out.extend_from_slice(&(v.len() as i32).to_be_bytes());
                    out.extend_from_slice(v);
                    while out.len() % 4 != 0 {
                        out.push(0);
                    }
                }
                OscValue::Time(v) => out.extend_from_slice(&v.to_be_bytes()),
                OscValue::Char(v) => out.extend_from_slice(&(*v as u32).to_be_bytes()),
                OscValue::Color(v) | OscValue::Midi(v) => out.extend_from_slice(v),
                OscValue::Bool(_) | OscValue::Nil | OscValue::Impulse => {}
            }
        }
        out
    }

    /// Un lote OSC con esos mensajes.
    pub fn bundle(time_tag: u64, messages: &[OscMessage]) -> Vec<u8> {
        let mut out = b"#bundle\0".to_vec();
        out.extend_from_slice(&time_tag.to_be_bytes());
        for m in messages {
            let bytes = message(m);
            out.extend_from_slice(&(bytes.len() as i32).to_be_bytes());
            out.extend_from_slice(&bytes);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(address: &str, args: Vec<OscValue>) -> OscMessage {
        OscMessage {
            address: address.to_owned(),
            args,
        }
    }

    #[test]
    fn lee_el_ejemplo_de_la_especificacion() {
        // "/oscillator/4/frequency" con un float 440.0, tal como aparece en la especificación.
        let bytes = [
            0x2f, 0x6f, 0x73, 0x63, 0x69, 0x6c, 0x6c, 0x61, 0x74, 0x6f, 0x72, 0x2f, 0x34, 0x2f, 0x66, 0x72, 0x65, 0x71,
            0x75, 0x65, 0x6e, 0x63, 0x79, 0x00, 0x2c, 0x66, 0x00, 0x00, 0x43, 0xdc, 0x00, 0x00,
        ];
        let packet = decode(&bytes).unwrap();
        assert_eq!(packet.time_tag, None);
        assert_eq!(
            packet.messages,
            vec![msg("/oscillator/4/frequency", vec![OscValue::Float(440.0)])]
        );
    }

    #[test]
    fn lee_el_segundo_ejemplo_de_la_especificacion() {
        // "/foo" con 1000, -1, "hello", 1.234 y 5.678.
        let bytes = [
            0x2f, 0x66, 0x6f, 0x6f, 0x00, 0x00, 0x00, 0x00, 0x2c, 0x69, 0x69, 0x73, 0x66, 0x66, 0x00, 0x00, 0x00, 0x00,
            0x03, 0xe8, 0xff, 0xff, 0xff, 0xff, 0x68, 0x65, 0x6c, 0x6c, 0x6f, 0x00, 0x00, 0x00, 0x3f, 0x9d, 0xf3, 0xb6,
            0x40, 0xb5, 0xb2, 0x2d,
        ];
        let packet = decode(&bytes).unwrap();
        assert_eq!(
            packet.messages,
            vec![msg(
                "/foo",
                vec![
                    OscValue::Int(1000),
                    OscValue::Int(-1),
                    OscValue::String("hello".into()),
                    OscValue::Float(1.234),
                    OscValue::Float(5.678),
                ]
            )]
        );
    }

    #[test]
    fn ida_y_vuelta_de_todos_los_tipos() {
        let original = msg(
            "/channel/1/stage/layer/10/foreground/file/name",
            vec![
                OscValue::Int(-7),
                OscValue::Long(1 << 40),
                OscValue::Float(0.5),
                OscValue::Double(-2.25),
                OscValue::String("ñandú.mp4".into()),
                OscValue::Blob(vec![1, 2, 3, 4, 5]),
                OscValue::Bool(true),
                OscValue::Bool(false),
                OscValue::Time(99),
                OscValue::Char('x'),
                OscValue::Color([1, 2, 3, 4]),
                OscValue::Midi([5, 6, 7, 8]),
                OscValue::Nil,
                OscValue::Impulse,
            ],
        );
        let packet = decode(&encode::message(&original)).unwrap();
        assert_eq!(packet.messages, vec![original]);
    }

    #[test]
    fn aplana_lotes_anidados_y_conserva_el_orden() {
        let a = msg("/a", vec![OscValue::Int(1)]);
        let b = msg("/b", vec![OscValue::String("dos".into())]);
        let c = msg("/c", vec![]);
        let inner = encode::bundle(5, std::slice::from_ref(&b));
        let mut outer = encode::bundle(42, std::slice::from_ref(&a));
        outer.extend_from_slice(&(inner.len() as i32).to_be_bytes());
        outer.extend_from_slice(&inner);
        let last = encode::message(&c);
        outer.extend_from_slice(&(last.len() as i32).to_be_bytes());
        outer.extend_from_slice(&last);

        let packet = decode(&outer).unwrap();
        assert_eq!(packet.time_tag, Some(42));
        assert_eq!(packet.messages, vec![a, b, c]);
    }

    #[test]
    fn un_lote_vacio_es_valido() {
        let packet = decode(&encode::bundle(7, &[])).unwrap();
        assert_eq!(packet.time_tag, Some(7));
        assert!(packet.messages.is_empty());
    }

    #[test]
    fn mensaje_sin_lista_de_tipos() {
        let packet = decode(b"/ping\0\0\0").unwrap();
        assert_eq!(packet.messages, vec![msg("/ping", vec![])]);
    }

    #[test]
    fn rechaza_lo_que_no_es_osc() {
        assert_eq!(decode(b""), Err(OscError::Truncated));
        assert_eq!(decode(b"hola"), Err(OscError::BadStart));
        assert_eq!(decode(b"/sin-terminador"), Err(OscError::BadString));
        assert_eq!(decode(b"/a\0\0if\0\0"), Err(OscError::MissingTypeTags));
        assert_eq!(decode(b"/a\0\0,z\0\0"), Err(OscError::UnknownType('z')));
        assert_eq!(decode(b"/a\0\0,i\0\0\0\0"), Err(OscError::Truncated));
        assert_eq!(decode(b"/a\0\0,s\0\0\xff\xfe\0\0"), Err(OscError::BadString));
    }

    #[test]
    fn rechaza_lotes_malformados() {
        assert_eq!(decode(b"#bundle\0\0\0"), Err(OscError::Truncated));
        let mut bad_size = encode::bundle(1, &[]);
        bad_size.extend_from_slice(&(-4i32).to_be_bytes());
        assert_eq!(decode(&bad_size), Err(OscError::BadSize));
        let mut too_long = encode::bundle(1, &[]);
        too_long.extend_from_slice(&64i32.to_be_bytes());
        too_long.extend_from_slice(b"/a\0\0");
        assert_eq!(decode(&too_long), Err(OscError::Truncated));
    }

    #[test]
    fn rechaza_anidamiento_excesivo() {
        let mut packet = encode::bundle(0, &[]);
        for _ in 0..12 {
            let mut outer = encode::bundle(0, &[]);
            outer.extend_from_slice(&(packet.len() as i32).to_be_bytes());
            outer.extend_from_slice(&packet);
            packet = outer;
        }
        assert_eq!(decode(&packet), Err(OscError::TooDeep));
    }

    #[test]
    fn nunca_entra_en_panico_con_bytes_arbitrarios() {
        // Generador determinista sencillo: lo que importa es que `decode` devuelva algo.
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let valid = encode::bundle(
            3,
            &[
                msg("/channel/1/framerate", vec![OscValue::Int(25), OscValue::Int(1)]),
                msg("/x", vec![OscValue::Blob(vec![9; 6])]),
            ],
        );
        for round in 0..20_000 {
            let mut bytes = valid.clone();
            for _ in 0..(1 + round % 4) {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let at = (seed as usize) % bytes.len();
                bytes[at] = (seed >> 32) as u8;
            }
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            bytes.truncate(1 + (seed as usize) % bytes.len());
            let _ = decode(&bytes);
        }
    }
}
