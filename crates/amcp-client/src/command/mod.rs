//! Los comandos AMCP con tipos.
//!
//! Cada comando es una estructura que sabe dos cosas: cómo se escribe como texto
//! AMCP y cómo se interpreta su respuesta. Ninguna de las dos necesita red, así
//! que se prueban comparando texto.

mod info;
mod playback;
mod query;

pub use info::{ChannelInfo, LayerInfo, Node, ProducerInfo};
pub use playback::{Call, Clear, ClipOptions, Load, Loadbg, Pause, Play, Resume, Stop};
pub use query::{
    Cinf, ClipDateTime, ClipInfo, ClipType, Cls, Custom, GetVersion, Info, InfoChannel, InfoEntry, InfoLayer,
    OscSubscribe, OscUnsubscribe,
};

use crate::protocol::RawResponse;
use crate::types::Version;

/// Un comando AMCP.
pub trait Command {
    /// Lo que entrega el comando cuando CasparCG responde bien.
    type Output;

    /// El texto del comando, sin el prefijo `REQ` ni el fin de línea.
    ///
    /// `version` es la familia del servidor, para los comandos que se escriben
    /// distinto según la versión.
    fn to_amcp(&self, version: Version) -> String;

    /// Interpreta una respuesta exitosa (código menor que 400).
    fn parse_response(&self, response: &RawResponse) -> Result<Self::Output, String>;
}

impl<C: Command + ?Sized> Command for &C {
    type Output = C::Output;

    fn to_amcp(&self, version: Version) -> String {
        (**self).to_amcp(version)
    }

    fn parse_response(&self, response: &RawResponse) -> Result<Self::Output, String> {
        (**self).parse_response(response)
    }
}

/// Valor de un parámetro adicional.
#[derive(Debug, Clone, PartialEq)]
pub enum CustomValue {
    /// Solo el nombre, sin valor: `LOOP`.
    Flag,
    /// Texto. Se manda entre comillas.
    Text(String),
    Int(i64),
    Float(f64),
    Bool(bool),
}

impl From<&str> for CustomValue {
    fn from(value: &str) -> Self {
        if value.is_empty() {
            CustomValue::Flag
        } else {
            CustomValue::Text(value.to_owned())
        }
    }
}
impl From<String> for CustomValue {
    fn from(value: String) -> Self {
        if value.is_empty() {
            CustomValue::Flag
        } else {
            CustomValue::Text(value)
        }
    }
}
impl From<i64> for CustomValue {
    fn from(value: i64) -> Self {
        CustomValue::Int(value)
    }
}
impl From<i32> for CustomValue {
    fn from(value: i32) -> Self {
        CustomValue::Int(value.into())
    }
}
impl From<u32> for CustomValue {
    fn from(value: u32) -> Self {
        CustomValue::Int(value.into())
    }
}
impl From<f64> for CustomValue {
    fn from(value: f64) -> Self {
        CustomValue::Float(value)
    }
}
impl From<bool> for CustomValue {
    fn from(value: bool) -> Self {
        CustomValue::Bool(value)
    }
}

/// Parámetros adicionales que se agregan al final de un comando, en el orden en
/// que se pusieron. Sirven para lo que la biblioteca todavía no cubre con tipos.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CustomParams(Vec<(String, CustomValue)>);

impl CustomParams {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn push(&mut self, key: impl Into<String>, value: impl Into<CustomValue>) {
        self.0.push((key.into(), value.into()));
    }

    pub fn push_flag(&mut self, key: impl Into<String>) {
        self.0.push((key.into(), CustomValue::Flag));
    }

    pub(crate) fn write(&self, line: &mut Line) {
        for (key, value) in &self.0 {
            line.push(key);
            match value {
                CustomValue::Flag => {}
                CustomValue::Text(text) => line.push(quote(text)),
                CustomValue::Int(n) => line.push(n.to_string()),
                CustomValue::Float(n) => line.push(n.to_string()),
                CustomValue::Bool(b) => line.push(b.to_string()),
            }
        }
    }
}

/// Pone un texto entre comillas para que CasparCG lo lea como un solo parámetro.
///
/// CasparCG trata `\` como inicio de una secuencia de escape y `"` como fin del
/// texto, así que los dos se escapan. Un salto de línea se manda como `\n`.
/// `casparcg-connection` no escapa nada: ahí una ruta con `\` llega alterada.
pub fn quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Deja un parámetro tal cual si CasparCG lo lee como una sola palabra, y entre
/// comillas si no.
pub fn token(value: &str) -> String {
    let needs_quotes = value.is_empty()
        || value
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '"' | '\\' | '(' | ')'));
    if needs_quotes { quote(value) } else { value.to_owned() }
}

/// Arma el texto de un comando juntando partes con un espacio.
pub(crate) struct Line(String);

impl Line {
    pub(crate) fn new(command: &str) -> Self {
        Line(command.to_owned())
    }

    /// Agrega una parte. Las partes vacías se omiten.
    pub(crate) fn push(&mut self, part: impl AsRef<str>) {
        let part = part.as_ref();
        if part.is_empty() {
            return;
        }
        if !self.0.is_empty() {
            self.0.push(' ');
        }
        self.0.push_str(part);
    }

    pub(crate) fn finish(self) -> String {
        self.0
    }
}

pub(crate) fn channel_layer(channel: u16, layer: u16) -> String {
    format!("{channel}-{layer}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comillas_y_escapes() {
        assert_eq!(quote("AMB"), "\"AMB\"");
        assert_eq!(quote("con espacio"), "\"con espacio\"");
        assert_eq!(quote(r"carpeta\clip"), r#""carpeta\\clip""#);
        assert_eq!(quote(r#"dice "hola""#), r#""dice \"hola\"""#);
        assert_eq!(quote("dos\r\nlíneas"), r#""dos\nlíneas""#);
        assert_eq!(quote(""), "\"\"");
    }

    #[test]
    fn palabra_o_comillas() {
        assert_eq!(token("SEEK"), "SEEK");
        assert_eq!(token("50"), "50");
        assert_eq!(token("dos palabras"), "\"dos palabras\"");
        assert_eq!(token(""), "\"\"");
        assert_eq!(token("a(b)"), "\"a(b)\"");
    }
}
