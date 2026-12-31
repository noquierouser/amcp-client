//! `DATA` and `THUMBNAIL` commands: stored data sets and thumbnails.

use super::playback::no_data;
use super::query::ClipDateTime;
use super::{Command, quote};
use crate::protocol::RawResponse;
use crate::types::Version;

/// `DATA STORE`: saves a text under a name, to use it later as the data of a
/// template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataStore {
    pub name: String,
    pub data: String,
}

impl DataStore {
    pub fn new(name: impl Into<String>, data: impl Into<String>) -> Self {
        DataStore {
            name: name.into(),
            data: data.into(),
        }
    }
}

impl Command for DataStore {
    type Output = ();

    fn to_amcp(&self, _version: Version) -> String {
        // `casparcg-connection` sends both unquoted, so a text with a space is cut.
        format!("DATA STORE {} {}", quote(&self.name), quote(&self.data))
    }

    fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
        no_data(response)
    }
}

/// `DATA RETRIEVE`: returns a stored text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataRetrieve {
    pub name: String,
}

impl DataRetrieve {
    pub fn new(name: impl Into<String>) -> Self {
        DataRetrieve { name: name.into() }
    }
}

impl Command for DataRetrieve {
    type Output = String;

    fn to_amcp(&self, _version: Version) -> String {
        format!("DATA RETRIEVE {}", quote(&self.name))
    }

    fn parse_response(&self, response: &RawResponse) -> Result<String, String> {
        Ok(response.data.join("\n"))
    }
}

/// `DATA LIST`: the names of the stored texts, of the whole folder or of a
/// subfolder. CasparCG returns them in capitals.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DataList {
    pub sub_directory: Option<String>,
}

impl DataList {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sub_directory(mut self, sub_directory: impl Into<String>) -> Self {
        self.sub_directory = Some(sub_directory.into());
        self
    }
}

impl Command for DataList {
    type Output = Vec<String>;

    fn to_amcp(&self, _version: Version) -> String {
        match self.sub_directory.as_deref().filter(|dir| !dir.is_empty()) {
            Some(dir) => format!("DATA LIST {}", quote(dir)),
            None => "DATA LIST".to_owned(),
        }
    }

    fn parse_response(&self, response: &RawResponse) -> Result<Vec<String>, String> {
        Ok(non_empty_lines(response))
    }
}

/// `DATA REMOVE`: deletes a stored text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataRemove {
    pub name: String,
}

impl DataRemove {
    pub fn new(name: impl Into<String>) -> Self {
        DataRemove { name: name.into() }
    }
}

impl Command for DataRemove {
    type Output = ();

    fn to_amcp(&self, _version: Version) -> String {
        format!("DATA REMOVE {}", quote(&self.name))
    }

    fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
        no_data(response)
    }
}

pub(super) fn non_empty_lines(response: &RawResponse) -> Vec<String> {
    response
        .data
        .iter()
        .map(|line| line.trim())
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// One line of `THUMBNAIL LIST`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThumbnailInfo {
    /// Name of the media file the thumbnail belongs to.
    pub name: String,
    /// When the thumbnail was made, if the line says so.
    pub changed: Option<ClipDateTime>,
    /// Size in bytes, if the line says so.
    pub size: Option<u64>,
    /// The line as it arrived.
    pub raw: String,
}

fn parse_thumbnail_info(line: &str) -> Option<ThumbnailInfo> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let (name, rest) = match line.strip_prefix('"') {
        Some(quoted) => {
            let end = quoted.find('"')?;
            (&quoted[..end], &quoted[end + 1..])
        }
        None => line.split_once(char::is_whitespace).unwrap_or((line, "")),
    };
    let mut fields = rest.split_whitespace();
    // The scanner writes the date as `20231201T101112`.
    let changed = fields
        .next()
        .and_then(|field| ClipDateTime::parse(&field.replace('T', "")));
    let size = fields.next().and_then(|field| field.parse().ok());
    Some(ThumbnailInfo {
        name: name.to_owned(),
        changed,
        size,
        raw: line.to_owned(),
    })
}

/// `THUMBNAIL LIST`: the thumbnails the media scanner has.
///
/// Like the other thumbnail commands, CasparCG does not answer it by itself:
/// it asks the media scanner.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThumbnailList {
    /// CasparCG 2.5 ignores it and lists everything.
    pub sub_directory: Option<String>,
}

impl ThumbnailList {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sub_directory(mut self, sub_directory: impl Into<String>) -> Self {
        self.sub_directory = Some(sub_directory.into());
        self
    }
}

impl Command for ThumbnailList {
    type Output = Vec<ThumbnailInfo>;

    fn to_amcp(&self, _version: Version) -> String {
        match self.sub_directory.as_deref().filter(|dir| !dir.is_empty()) {
            Some(dir) => format!("THUMBNAIL LIST {}", quote(dir)),
            None => "THUMBNAIL LIST".to_owned(),
        }
    }

    fn parse_response(&self, response: &RawResponse) -> Result<Vec<ThumbnailInfo>, String> {
        Ok(response
            .data
            .iter()
            .filter_map(|line| parse_thumbnail_info(line))
            .collect())
    }
}

/// `THUMBNAIL RETRIEVE`: the thumbnail of a media file, as the server sends
/// it: an image encoded in base64.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThumbnailRetrieve {
    pub filename: String,
}

impl ThumbnailRetrieve {
    pub fn new(filename: impl Into<String>) -> Self {
        ThumbnailRetrieve {
            filename: filename.into(),
        }
    }
}

impl Command for ThumbnailRetrieve {
    type Output = String;

    fn to_amcp(&self, _version: Version) -> String {
        format!("THUMBNAIL RETRIEVE {}", quote(&self.filename))
    }

    fn parse_response(&self, response: &RawResponse) -> Result<String, String> {
        // The image can arrive split in lines; base64 does not care.
        Ok(response.data.iter().map(|line| line.trim()).collect())
    }
}

/// `THUMBNAIL GENERATE`: makes again the thumbnail of a media file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThumbnailGenerate {
    pub filename: String,
}

impl ThumbnailGenerate {
    pub fn new(filename: impl Into<String>) -> Self {
        ThumbnailGenerate {
            filename: filename.into(),
        }
    }
}

impl Command for ThumbnailGenerate {
    type Output = ();

    fn to_amcp(&self, _version: Version) -> String {
        format!("THUMBNAIL GENERATE {}", quote(&self.filename))
    }

    fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
        no_data(response)
    }
}

/// `THUMBNAIL GENERATE_ALL`: makes again every thumbnail.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ThumbnailGenerateAll;

impl Command for ThumbnailGenerateAll {
    type Output = ();

    fn to_amcp(&self, _version: Version) -> String {
        "THUMBNAIL GENERATE_ALL".to_owned()
    }

    fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
        no_data(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const V: Version = Version::V23;

    fn response(code: u16, data: &[&str]) -> RawResponse {
        RawResponse {
            req_id: None,
            code,
            text: "OK".into(),
            data: data.iter().map(|line| (*line).to_owned()).collect(),
        }
    }

    #[test]
    fn data_commands() {
        assert_eq!(
            DataStore::new("my data", r#"{"a":"b c"}"#).to_amcp(V),
            r#"DATA STORE "my data" "{\"a\":\"b c\"}""#
        );
        assert_eq!(DataRetrieve::new("x/y").to_amcp(V), r#"DATA RETRIEVE "x/y""#);
        assert_eq!(DataList::new().to_amcp(V), "DATA LIST");
        assert_eq!(DataList::new().sub_directory("sub").to_amcp(V), r#"DATA LIST "sub""#);
        assert_eq!(DataRemove::new("x").to_amcp(V), r#"DATA REMOVE "x""#);
    }

    #[test]
    fn data_responses() {
        assert_eq!(
            DataRetrieve::new("x")
                .parse_response(&response(201, &["line 1\nline 2"]))
                .unwrap(),
            "line 1\nline 2"
        );
        assert_eq!(
            DataList::new()
                .parse_response(&response(200, &["A", "SUB/B", ""]))
                .unwrap(),
            vec!["A".to_owned(), "SUB/B".to_owned()]
        );
    }

    #[test]
    fn thumbnail_commands() {
        assert_eq!(ThumbnailList::new().to_amcp(V), "THUMBNAIL LIST");
        assert_eq!(
            ThumbnailRetrieve::new("my clip").to_amcp(V),
            r#"THUMBNAIL RETRIEVE "my clip""#
        );
        assert_eq!(ThumbnailGenerate::new("AMB").to_amcp(V), r#"THUMBNAIL GENERATE "AMB""#);
        assert_eq!(ThumbnailGenerateAll.to_amcp(V), "THUMBNAIL GENERATE_ALL");
    }

    #[test]
    fn thumbnail_responses() {
        let list = ThumbnailList::new()
            .parse_response(&response(200, &[r#""MY CLIP" 20231201T101112 4567"#, "", "OTHER"]))
            .unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "MY CLIP");
        assert_eq!(list[0].size, Some(4567));
        assert!(list[0].changed.is_some());
        assert_eq!(list[1].name, "OTHER");
        assert_eq!(list[1].size, None);
        assert_eq!(
            ThumbnailRetrieve::new("a")
                .parse_response(&response(201, &["AAAA", "BBBB"]))
                .unwrap(),
            "AAAABBBB"
        );
    }
}
