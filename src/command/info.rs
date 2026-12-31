//! Reading the XML that `INFO` answers for a channel or a layer.

/// An element of the state XML, with its text and its children.
///
/// CasparCG writes lists by repeating the element: the time of a clip arrives
/// as two consecutive `<time>`. That is why the children are a list and not a map.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Node {
    pub name: String,
    pub text: String,
    pub children: Vec<Node>,
}

impl Node {
    /// The first child with that name.
    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|child| child.name == name)
    }

    /// Walks down a `/`-separated path, taking the first child of each name.
    pub fn find(&self, path: &str) -> Option<&Node> {
        path.split('/')
            .filter(|part| !part.is_empty())
            .try_fold(self, |node, part| node.child(part))
    }

    /// The text of the first element at that path.
    pub fn text_at(&self, path: &str) -> Option<&str> {
        self.find(path).map(|node| node.text.as_str())
    }

    /// The texts of all the repeated elements at the end of that path:
    /// `values("file/time")` gives the two `<time>` values.
    pub fn values(&self, path: &str) -> Vec<&str> {
        let (parent, name) = match path.rsplit_once('/') {
            Some((parent, name)) => (self.find(parent), name),
            None => (Some(self), path),
        };
        parent
            .map(|parent| {
                parent
                    .children
                    .iter()
                    .filter(|child| child.name == name)
                    .map(|child| child.text.as_str())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn numbers(&self, path: &str) -> Vec<f64> {
        self.values(path)
            .iter()
            .filter_map(|text| text.trim().parse().ok())
            .collect()
    }

    fn pair(&self, path: &str) -> Option<(f64, f64)> {
        match self.numbers(path).as_slice() {
            [a, b, ..] => Some((*a, *b)),
            _ => None,
        }
    }

    fn flag(&self, path: &str) -> Option<bool> {
        match self.text_at(path)?.trim() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        }
    }
}

/// What is in the foreground or the background of a layer.
///
/// The methods read the fields CasparCG 2.5 reports for a file. The rest
/// is available in [`ProducerInfo::node`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProducerInfo {
    pub node: Node,
}

impl ProducerInfo {
    /// Producer type: `ffmpeg`, `empty`, `html`, etc.
    pub fn producer(&self) -> Option<&str> {
        self.node.text_at("producer")
    }

    /// `true` if nothing is loaded.
    pub fn is_empty(&self) -> bool {
        matches!(self.producer(), None | Some("empty"))
    }

    /// File name, as CasparCG reports it.
    pub fn file_name(&self) -> Option<&str> {
        self.node.text_at("file/name")
    }

    /// File path on the server.
    pub fn file_path(&self) -> Option<&str> {
        self.node.text_at("file/path")
    }

    /// Current position and total duration of the file, in seconds.
    pub fn file_time(&self) -> Option<(f64, f64)> {
        self.node.pair("file/time")
    }

    /// In point and duration of the section being played, in seconds.
    pub fn file_clip(&self) -> Option<(f64, f64)> {
        self.node.pair("file/clip")
    }

    pub fn is_paused(&self) -> Option<bool> {
        self.node.flag("paused")
    }

    pub fn is_looping(&self) -> Option<bool> {
        self.node.flag("loop")
    }
}

/// State of a layer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LayerInfo {
    pub layer: u32,
    /// What is loaded in the background.
    pub background: ProducerInfo,
    /// What is on air.
    pub foreground: ProducerInfo,
}

/// State of a channel: the response of `INFO <channel>` or `INFO <channel>-<layer>`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChannelInfo {
    /// Name of the video format. CasparCG 2.5 reports it.
    pub format: Option<String>,
    /// Frames per second as a fraction: `(25, 1)`.
    pub framerate: Option<(u32, u32)>,
    /// Audio mixer volumes, when the channel reports them.
    pub audio_volumes: Vec<f64>,
    /// The layers that hold something, ordered by number.
    pub layers: Vec<LayerInfo>,
    /// The whole `<channel>` element.
    pub root: Node,
}

impl ChannelInfo {
    pub fn layer(&self, layer: u32) -> Option<&LayerInfo> {
        self.layers.iter().find(|info| info.layer == layer)
    }

    /// Frames per second.
    pub fn frame_rate(&self) -> Option<f64> {
        let (num, den) = self.framerate?;
        (den > 0).then(|| f64::from(num) / f64::from(den))
    }
}

fn to_node(xml: roxmltree::Node<'_, '_>) -> Node {
    let children: Vec<Node> = xml
        .children()
        .filter(roxmltree::Node::is_element)
        .map(to_node)
        .collect();
    let text = if children.is_empty() {
        xml.text().unwrap_or_default().to_owned()
    } else {
        String::new()
    };
    Node {
        name: xml.tag_name().name().to_owned(),
        text,
        children,
    }
}

/// Reads any XML answer into a [`Node`].
pub(crate) fn parse_xml(xml: &str) -> Result<Node, String> {
    let document = roxmltree::Document::parse(xml.trim()).map_err(|e| format!("invalid XML: {e}"))?;
    Ok(to_node(document.root_element()))
}

pub(crate) fn parse_channel_info(xml: &str) -> Result<ChannelInfo, String> {
    let document = roxmltree::Document::parse(xml.trim()).map_err(|e| format!("invalid XML: {e}"))?;
    let root = document.root_element();
    if root.tag_name().name() != "channel" {
        return Err(format!("expected <channel> and got <{}>", root.tag_name().name()));
    }
    let root = to_node(root);

    let framerate = match root.values("framerate").as_slice() {
        [num, den, ..] => num.trim().parse().ok().zip(den.trim().parse().ok()),
        [num] => num.trim().parse().ok().map(|num| (num, 1)),
        [] => None,
    };

    let mut layers: Vec<LayerInfo> = root
        .find("stage/layer")
        .map(|stage| {
            stage
                .children
                .iter()
                .filter_map(|child| {
                    let layer = child.name.strip_prefix("layer_")?.parse().ok()?;
                    Some(LayerInfo {
                        layer,
                        background: ProducerInfo {
                            node: child.child("background").cloned().unwrap_or_default(),
                        },
                        foreground: ProducerInfo {
                            node: child.child("foreground").cloned().unwrap_or_default(),
                        },
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    layers.sort_by_key(|info| info.layer);

    Ok(ChannelInfo {
        format: root.text_at("format").map(str::to_owned),
        framerate,
        audio_volumes: root.numbers("mixer/audio/volume"),
        layers,
        root,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_channel_original() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
		<channel>
		   <framerate>50</framerate>
		   <framerate>1</framerate>
		   <mixer>
			  <audio>
				 <volume>0</volume>
				 <volume>0</volume>
			  </audio>
		   </mixer>
		</channel>"#;
        let info = parse_channel_info(xml).unwrap();
        assert_eq!(info.framerate, Some((50, 1)));
        assert_eq!(info.frame_rate(), Some(50.0));
        assert_eq!(info.audio_volumes, vec![0.0, 0.0]);
        assert!(info.layers.is_empty());
    }

    #[test]
    fn channel_with_a_clip_original() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
		<channel>
		   <framerate>50</framerate>
		   <framerate>1</framerate>
		   <mixer>
			  <audio>
				 <volume>0</volume><volume>0</volume><volume>0</volume><volume>0</volume>
				 <volume>0</volume><volume>0</volume><volume>0</volume><volume>0</volume>
			  </audio>
		   </mixer>
		   <stage>
			  <layer>
				 <layer_10>
					<background>
					   <producer>empty</producer>
					</background>
					<foreground>
					   <file>
						  <clip>0</clip>
						  <clip>596.48000000000002</clip>
						  <name>AMB.mp4</name>
						  <path>media/AMB.mp4</path>
						  <streams>
							 <file>
								<streams_0><fps>0</fps><fps>0</fps></streams_0>
								<streams_1><fps>24</fps><fps>1</fps></streams_1>
							 </file>
						  </streams>
						  <time>288.80000000000001</time>
						  <time>596.48000000000002</time>
					   </file>
					   <loop>false</loop>
					   <paused>true</paused>
					   <producer>ffmpeg</producer>
					</foreground>
				 </layer_10>
			  </layer>
		   </stage>
		</channel>"#;
        let info = parse_channel_info(xml).unwrap();
        assert_eq!(info.audio_volumes.len(), 8);
        assert_eq!(info.layers.len(), 1);
        let layer = info.layer(10).unwrap();
        assert!(layer.background.is_empty());
        let fg = &layer.foreground;
        assert_eq!(fg.producer(), Some("ffmpeg"));
        assert_eq!(fg.file_name(), Some("AMB.mp4"));
        assert_eq!(fg.file_path(), Some("media/AMB.mp4"));
        assert_eq!(fg.file_time(), Some((288.8, 596.48)));
        assert_eq!(fg.file_clip(), Some((0.0, 596.48)));
        assert_eq!(fg.is_paused(), Some(true));
        assert_eq!(fg.is_looping(), Some(false));
        assert_eq!(fg.node.values("file/streams/file/streams_1/fps"), vec!["24", "1"]);
    }

    #[test]
    fn real_response_from_casparcg_2_5_1() {
        // Copied from `INFO 1` on a CasparCG 2.5.1 with no consumers configured:
        // it has no <mixer>, which `casparcg-connection` takes for granted.
        let xml = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<channel>\n   <format>720p2500</format>\n   <framerate>25</framerate>\n   <framerate>1</framerate>\n   <stage>\n      <layer>\n         <layer_20>\n            <background>\n               <producer>empty</producer>\n            </background>\n            <foreground>\n               <producer>empty</producer>\n            </foreground>\n         </layer_20>\n         <layer_10>\n            <background>\n               <producer>empty</producer>\n            </background>\n            <foreground>\n               <file>\n                  <clip>0</clip>\n                  <clip>10</clip>\n                  <name>AMCP_TEST_10S</name>\n                  <path>/casparcg/media/AMCP_TEST_10S.mp4</path>\n                  <time>0.88</time>\n                  <time>10</time>\n               </file>\n               <loop>false</loop>\n               <paused>false</paused>\n               <producer>ffmpeg</producer>\n            </foreground>\n         </layer_10>\n      </layer>\n   </stage>\n</channel>\n";
        let info = parse_channel_info(xml).unwrap();
        assert_eq!(info.format.as_deref(), Some("720p2500"));
        assert_eq!(info.framerate, Some((25, 1)));
        assert!(info.audio_volumes.is_empty());
        assert_eq!(info.layers.iter().map(|l| l.layer).collect::<Vec<_>>(), vec![10, 20]);
        let fg = &info.layer(10).unwrap().foreground;
        assert_eq!(fg.file_name(), Some("AMCP_TEST_10S"));
        assert_eq!(fg.file_time(), Some((0.88, 10.0)));
        assert!(!fg.is_empty());
        assert!(info.layer(20).unwrap().foreground.is_empty());
        assert!(info.layer(30).is_none());
    }

    #[test]
    fn what_is_not_channel_xml_is_an_error() {
        assert!(parse_channel_info("not xml").is_err());
        assert!(parse_channel_info("<paths><media-path>x</media-path></paths>").is_err());
        assert!(parse_channel_info("").is_err());
    }

    #[test]
    fn minimal_channel() {
        let info = parse_channel_info("<channel/>").unwrap();
        assert_eq!(info.framerate, None);
        assert!(info.layers.is_empty());
    }
}
