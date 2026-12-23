//! The AMCP protocol seen as text: responses, codes and the decoder.
//!
//! This module does no networking and uses no clock. It takes bytes and returns messages, so
//! that everything that can fail when reading a response can be tested without a server.

use std::collections::VecDeque;

/// Cap on bytes buffered without finding a line ending. Keeps a server that
/// sends garbage with no `\r\n` from growing memory without limit.
const MAX_PENDING_BYTES: usize = 16 * 1024 * 1024;

/// The family a response code belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResponseKind {
    /// 1xx: information about an event.
    Info,
    /// 2xx: the command was executed.
    Ok,
    /// 4xx: the command is wrong or asks for something that does not exist.
    ClientError,
    /// 5xx: the server could not execute the command.
    ServerError,
    /// Any other code.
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

/// Description of a known response code.
///
/// The table is the one from `casparcg-connection`, plus code 504, which CasparCG 2.5
/// sends when its command queue is full.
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

/// A response from CasparCG as it arrived, with its data unparsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawResponse {
    /// Request identifier (`RES <id> ...`), if the response carries one.
    pub req_id: Option<String>,
    /// Three-digit code.
    pub code: u16,
    /// Text after the code, for example `PLAY OK` or `QUEUE OVERFLOW`.
    pub text: String,
    /// Data lines. Empty for responses that carry no data.
    pub data: Vec<String>,
}

impl RawResponse {
    pub fn kind(&self) -> ResponseKind {
        ResponseKind::from_code(self.code)
    }

    /// Name of the command it answers, when the server includes it.
    ///
    /// It is the text without the final word `OK`, `ERROR` or `FAILED`: for
    /// `202 INFO CONFIG OK` it is `INFO CONFIG`. Some responses do not name
    /// the command (`400 ERROR`) or do not end in those words (`504 QUEUE OVERFLOW`).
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

/// A complete message received from the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Incoming {
    /// Response to `PING`. Carries the text the server echoes after `PONG`.
    Pong(String),
    /// Response to a command.
    Response(RawResponse),
    /// A line that is not a recognisable response. Returned so it can be logged.
    Unrecognized(String),
}

/// Splits a status line into identifier, code and text.
///
/// Accepts `RES <id> 202 PLAY OK`, `202 PLAY OK`, `400 ERROR` and also shapes
/// CasparCG 2.5 really sends that do not end in `OK`, `ERROR` or `FAILED`,
/// such as `504 QUEUE OVERFLOW`, `403 OSC SUBSCRIBE BAD PORT` or `402  ERROR`.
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

/// Turns the byte stream of the connection into complete messages.
///
/// Responses can arrive split at any point, even in the middle of a
/// multi-byte character, or several together in one packet. The decoder
/// keeps what is incomplete until the rest arrives.
///
/// The only line separator is `\r\n`. A lone `\n` is part of the line: that is how
/// the `INFO` XML arrives, taking several lines of text inside a single
/// protocol line.
#[derive(Debug, Default)]
pub struct Decoder {
    pending: Vec<u8>,
    lines: VecDeque<String>,
}

impl Decoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Drops whatever was left half-read. Used when the connection is lost or regained,
    /// because a cut response will never be completed.
    pub fn reset(&mut self) {
        self.pending.clear();
        self.lines.clear();
    }

    /// Whether a response is half-received.
    pub fn has_partial(&self) -> bool {
        !self.pending.is_empty() || !self.lines.is_empty()
    }

    /// Adds freshly read bytes and returns the messages that are now complete.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Incoming> {
        // The separator only needs to be searched from one byte before the new data,
        // in case the `\r` arrived in the previous packet.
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
                "dropped an unterminated line that exceeded the maximum size".to_owned(),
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
                // Lone empty lines add nothing.
                if !line.is_empty() {
                    out.push(Incoming::Unrecognized(line));
                }
                continue;
            };

            let data = match code {
                // Several data lines, ended by an empty line.
                200 => {
                    let Some(end) = self.lines.iter().skip(1).position(String::is_empty) else {
                        return; // The end is missing: wait for more.
                    };
                    self.lines.pop_front();
                    let data: Vec<String> = self.lines.drain(..end).collect();
                    self.lines.pop_front(); // the empty line
                    data
                }
                // A single data line.
                201 | 400 => {
                    if self.lines.len() < 2 {
                        return; // The data line is missing: wait for more.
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
    fn status_line_with_and_without_identifier() {
        assert_eq!(
            parse_status_line("RES abc 202 PLAY OK"),
            Some((Some("abc".into()), 202, "PLAY OK".into()))
        );
        assert_eq!(parse_status_line("202 PLAY OK"), Some((None, 202, "PLAY OK".into())));
        assert_eq!(parse_status_line("400 ERROR"), Some((None, 400, "ERROR".into())));
        assert_eq!(parse_status_line("500 FAILED"), Some((None, 500, "FAILED".into())));
    }

    #[test]
    fn status_line_with_real_shapes_from_casparcg_2_5() {
        // Seen on a real CasparCG 2.5.1 or in its source.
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
    fn lines_that_are_not_status_lines() {
        for line in [
            "",
            "PONG",
            "hello",
            "20 OK",
            "2020 OK",
            "202OK",
            "RES 202 OK",
            "RES  202 OK",
            "<?xml",
        ] {
            assert_eq!(parse_status_line(line), None, "{line:?}");
        }
        // A clip name starting with three digits would be mistaken for a status
        // only outside a data block; inside the block it is not parsed.
        assert!(parse_status_line("100 AÑOS").is_some());
    }

    #[test]
    fn response_action() {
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
    fn complete_response_without_data() {
        let mut d = Decoder::new();
        assert_eq!(
            d.feed(b"RES cmd1 202 PLAY OK\r\n"),
            vec![response(Some("cmd1"), 202, "PLAY OK", &[])]
        );
        assert!(!d.has_partial());
    }

    #[test]
    fn response_with_one_data_line() {
        let mut d = Decoder::new();
        assert_eq!(
            d.feed(b"RES v 201 VERSION OK\r\n2.5.1 N/A Stable\r\n"),
            vec![response(Some("v"), 201, "VERSION OK", &["2.5.1 N/A Stable"])]
        );
    }

    #[test]
    fn response_with_several_lines() {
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
    fn empty_list() {
        let mut d = Decoder::new();
        assert_eq!(d.feed(b"200 CLS OK\r\n\r\n"), vec![response(None, 200, "CLS OK", &[])]);
    }

    #[test]
    fn error_400_carries_the_rejected_command() {
        let mut d = Decoder::new();
        assert_eq!(
            d.feed(b"RES r4 400 ERROR\r\nREQ r4 FOO BAR\r\n"),
            vec![response(Some("r4"), 400, "ERROR", &["REQ r4 FOO BAR"])]
        );
    }

    #[test]
    fn multi_line_xml_is_a_single_data_item() {
        // This is how `INFO 1` answers on CasparCG 2.5.1: the XML uses `\n` and ends in `\n\r\n`.
        let xml = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<channel>\n   <format>720p2500</format>\n</channel>\n";
        let wire = format!("RES x 201 INFO OK\r\n{xml}\r\n");
        let mut d = Decoder::new();
        assert_eq!(
            d.feed(wire.as_bytes()),
            vec![response(Some("x"), 201, "INFO OK", &[xml])]
        );
    }

    #[test]
    fn response_split_byte_by_byte() {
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
    fn split_at_every_cut_point() {
        let wire =
            "PONG abc\r\nRES a 201 VERSION OK\r\n2.5.1\r\nRES b 200 INFO OK\r\n1 PAL PLAYING\r\n\r\n202 STOP OK\r\n";
        let mut whole = Decoder::new();
        let expected = whole.feed(wire.as_bytes());
        assert_eq!(expected.len(), 4);
        for cut in 0..=wire.len() {
            let mut d = Decoder::new();
            let mut got = d.feed(&wire.as_bytes()[..cut]);
            got.extend(d.feed(&wire.as_bytes()[cut..]));
            assert_eq!(got, expected, "cut at {cut}");
        }
    }

    #[test]
    fn several_responses_in_one_packet() {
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
    fn waits_for_the_end_of_a_list() {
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
    fn waits_for_the_data_line() {
        let mut d = Decoder::new();
        assert_eq!(d.feed(b"201 VERSION OK\r\n"), vec![]);
        assert_eq!(d.feed(b"2.5.1\r"), vec![]);
        assert_eq!(d.feed(b"\n"), vec![response(None, 201, "VERSION OK", &["2.5.1"])]);
    }

    #[test]
    fn data_that_looks_like_a_status_does_not_cut_the_list() {
        // A clip named `202 PLAY OK` inside a CLS is data, not a response.
        let mut d = Decoder::new();
        assert_eq!(
            d.feed(b"200 CLS OK\r\n202 PLAY OK\r\n\r\n"),
            vec![response(None, 200, "CLS OK", &["202 PLAY OK"])]
        );
    }

    #[test]
    fn pong_with_and_without_text() {
        let mut d = Decoder::new();
        assert_eq!(
            d.feed(b"PONG\r\nPONG abc def\r\n"),
            vec![Incoming::Pong(String::new()), Incoming::Pong("abc def".into())]
        );
    }

    #[test]
    fn pong_between_responses() {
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
    fn unknown_line_is_returned_and_does_not_stop_what_follows() {
        let mut d = Decoder::new();
        assert_eq!(
            d.feed(b"garbage\r\n\r\nRES 1 202 PLAY OK\r\n"),
            vec![
                Incoming::Unrecognized("garbage".into()),
                response(Some("1"), 202, "PLAY OK", &[])
            ]
        );
    }

    #[test]
    fn reset_drops_what_is_incomplete() {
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
    fn invalid_utf8_does_not_break() {
        let mut d = Decoder::new();
        let got = d.feed(b"201 CINF OK\r\n\"\xff\xfe\"  MOVIE\r\n");
        assert_eq!(got.len(), 1);
    }

    #[test]
    fn a_lone_line_feed_does_not_end_the_line() {
        let mut d = Decoder::new();
        assert_eq!(d.feed(b"202 PLAY OK\n"), vec![]);
        assert_eq!(d.feed(b"\r\n"), vec![response(None, 202, "PLAY OK", &[])]);
    }
}
