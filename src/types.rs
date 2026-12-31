//! Named values that appear in commands: versions, transitions and modes.

use std::fmt;

/// CasparCG version family, as `casparcg-connection` tells them apart.
///
/// It only matters when building command text. Today the only difference is
/// 2.1, which uses other names for the filters when loading a clip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Version {
    /// CasparCG 2.1.x
    V21,
    /// CasparCG 2.2.x
    V22,
    /// CasparCG 2.3 and later, including 2.4 and 2.5.
    V23,
}

impl Version {
    /// The family assumed when the server version is unknown.
    pub const DEFAULT: Version = Version::V23;

    /// Works out the family from the text `VERSION` answers, for example
    /// `2.5.1 N/A Stable`. Returns `None` if the version is not supported
    /// (2.0 and earlier) or the text cannot be understood.
    pub fn detect(full_version: &str) -> Option<Version> {
        let mut parts = full_version.trim().split('.');
        let major: u32 = leading_number(parts.next()?)?;
        if major > 2 {
            return Some(Version::V23);
        }
        let minor: u32 = leading_number(parts.next()?)?;
        if major < 2 {
            return None;
        }
        match minor {
            1 => Some(Version::V21),
            2 => Some(Version::V22),
            m if m >= 3 => Some(Version::V23),
            _ => None,
        }
    }
}

fn leading_number(text: &str) -> Option<u32> {
    let digits: String = text.trim().chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// What is known about the version of the connected server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionInfo {
    /// The family commands are built for.
    pub version: Version,
    /// The full text the server answered. Empty if it did not answer.
    pub full_version: String,
    /// `false` if the server did not answer `VERSION` or answered an unsupported
    /// version, in which case `version` is only the assumed one.
    pub detected: bool,
}

impl VersionInfo {
    /// The major and minor numbers the server reported, such as `(2, 4)`.
    /// `None` if it did not answer `VERSION` with something that starts with them.
    pub fn number(&self) -> Option<(u32, u32)> {
        let mut parts = self.full_version.trim().split('.');
        let major = parts.next()?.trim().parse().ok()?;
        let minor = leading_number(parts.next()?)?;
        Some((major, minor))
    }

    /// Whether the server groups commands with `BEGIN` and `COMMIT`. CasparCG
    /// has them since 2.4. A server of unknown version is taken to have them.
    pub fn has_batches(&self) -> bool {
        self.number().is_none_or(|number| number >= (2, 4))
    }
}

macro_rules! amcp_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident => $text:literal,)+ }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name { $($(#[$vmeta])* $variant,)+ }

        impl $name {
            /// All the variants.
            pub const ALL: &'static [$name] = &[$($name::$variant,)+];

            /// The text sent in the command.
            pub fn as_str(&self) -> &'static str {
                match self { $($name::$variant => $text,)+ }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

amcp_enum! {
    /// A simple transition type. The sting is separate, see [`Transition`].
    TransitionType {
        Cut => "CUT",
        Mix => "MIX",
        Push => "PUSH",
        Wipe => "WIPE",
        Slide => "SLIDE",
        /// Available in CasparCG 2.5. Not in `casparcg-connection`.
        FadeCut => "FADECUT",
        /// Available in CasparCG 2.5. Not in `casparcg-connection`.
        CutFade => "CUTFADE",
        /// Available in CasparCG 2.5. Not in `casparcg-connection`.
        VFade => "VFADE",
    }
}

amcp_enum! {
    /// Direction of the transitions that move.
    Direction {
        Left => "LEFT",
        Right => "RIGHT",
        /// Available in CasparCG 2.5. Not in `casparcg-connection`.
        Up => "UP",
        /// Available in CasparCG 2.5. Not in `casparcg-connection`.
        Down => "DOWN",
    }
}

amcp_enum! {
    /// Animation curve of a transition.
    Tween {
        Linear => "LINEAR",
        None => "EASENONE",
        InQuad => "EASEINQUAD",
        OutQuad => "EASEOUTQUAD",
        InOutQuad => "EASEINOUTQUAD",
        OutInQuad => "EASEOUTINQUAD",
        InCubic => "EASEINCUBIC",
        OutCubic => "EASEOUTCUBIC",
        InOutCubic => "EASEINOUTCUBIC",
        OutInCubic => "EASEOUTINCUBIC",
        InQuart => "EASEINQUART",
        OutQuart => "EASEOUTQUART",
        InOutQuart => "EASEINOUTQUART",
        OutInQuart => "EASEOUTINQUART",
        InQuint => "EASEINQUINT",
        OutQuint => "EASEOUTQUINT",
        InOutQuint => "EASEINOUTQUINT",
        OutInQuint => "EASEOUTINQUINT",
        InSine => "EASEINSINE",
        OutSine => "EASEOUTSINE",
        InOutSine => "EASEINOUTSINE",
        OutInSine => "EASEOUTINSINE",
        InExpo => "EASEINEXPO",
        OutExpo => "EASEOUTEXPO",
        InOutExpo => "EASEINOUTEXPO",
        OutInExpo => "EASEOUTINEXPO",
        InCirc => "EASEINCIRC",
        OutCirc => "EASEOUTCIRC",
        InOutCirc => "EASEINOUTCIRC",
        OutInCirc => "EASEOUTINCIRC",
        InElastic => "EASEINELASTIC",
        OutElastic => "EASEOUTELASTIC",
        InOutElastic => "EASEINOUTELASTIC",
        OutInElastic => "EASEOUTINELASTIC",
        InBack => "EASEINBACK",
        OutBack => "EASEOUTBACK",
        InOutBack => "EASEINOUTBACK",
        /// The name has an extra `T` (`OUTINT`). That is what CasparCG calls it.
        OutInBack => "EASEOUTINTBACK",
        OutBounce => "EASEOUTBOUNCE",
        InBounce => "EASEINBOUNCE",
        InOutBounce => "EASEINOUTBOUNCE",
        OutInBounce => "EASEOUTINBOUNCE",
    }
}

amcp_enum! {
    /// How a file or image is fitted to the channel size. Since CasparCG 2.5.0.
    ScaleMode {
        Stretch => "STRETCH",
        Fit => "FIT",
        Fill => "FILL",
        Original => "ORIGINAL",
        HFill => "HFILL",
        VFill => "VFILL",
    }
}

/// Transition used when loading or playing a clip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Transition {
    /// Cut, mix, push and the other simple transitions.
    Basic {
        kind: TransitionType,
        /// Duration in frames.
        duration: u32,
        tween: Option<Tween>,
        direction: Option<Direction>,
    },
    /// Transition with an animated mask.
    Sting(Sting),
}

/// Parameters of a sting transition.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sting {
    pub mask_file: String,
    pub overlay_file: Option<String>,
    /// Frame at which one clip is swapped for the other (`TRIGGER_POINT`).
    pub delay: Option<u32>,
    pub audio_fade_start: Option<u32>,
    pub audio_fade_duration: Option<u32>,
}

impl Transition {
    pub fn new(kind: TransitionType, duration: u32) -> Self {
        Transition::Basic {
            kind,
            duration,
            tween: None,
            direction: None,
        }
    }

    pub fn cut() -> Self {
        Self::new(TransitionType::Cut, 0)
    }

    pub fn mix(duration: u32) -> Self {
        Self::new(TransitionType::Mix, duration)
    }

    pub fn sting(mask_file: impl Into<String>) -> Self {
        Transition::Sting(Sting {
            mask_file: mask_file.into(),
            ..Sting::default()
        })
    }

    /// Sets the curve. Has no effect on a sting.
    pub fn tween(mut self, value: Tween) -> Self {
        if let Transition::Basic { tween, .. } = &mut self {
            *tween = Some(value);
        }
        self
    }

    /// Sets the direction. Has no effect on a sting.
    pub fn direction(mut self, value: Direction) -> Self {
        if let Transition::Basic { direction, .. } = &mut self {
            *direction = Some(value);
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_the_version_family() {
        // The same cases as `casparcg-connection`.
        assert_eq!(Version::detect("2.1.0.f207a33 STABLE"), Some(Version::V21));
        assert_eq!(Version::detect("2.2.0 66a9e3e2 Stable"), Some(Version::V22));
        assert_eq!(Version::detect("2.3.0 N/A Stable"), Some(Version::V23));
        assert_eq!(Version::detect("2.0.7.e9fc25a Stable"), None);
        assert_eq!(Version::detect("2.4.0 N/A Stable"), Some(Version::V23));
        // Real response from a CasparCG 2.5.1.
        assert_eq!(Version::detect("2.5.1 N/A Stable"), Some(Version::V23));
        assert_eq!(Version::detect("3.0.0"), Some(Version::V23));
        assert_eq!(Version::detect("1.8.0"), None);
        assert_eq!(Version::detect(""), None);
        assert_eq!(Version::detect("not a version"), None);
    }

    #[test]
    fn families_are_ordered() {
        assert!(Version::V21 < Version::V22 && Version::V22 < Version::V23);

        let info = |text: &str| VersionInfo {
            version: Version::detect(text).unwrap_or(Version::DEFAULT),
            full_version: text.to_owned(),
            detected: true,
        };
        assert_eq!(info("2.4.3 N/A Stable").number(), Some((2, 4)));
        assert_eq!(info("2.1.0.f207a33 STABLE").number(), Some((2, 1)));
        assert_eq!(info("").number(), None);
        assert!(info("2.5.1 N/A Stable").has_batches());
        assert!(info("2.4.0 N/A Stable").has_batches());
        assert!(!info("2.3.3 N/A Stable").has_batches());
        assert!(!info("2.1.0.f207a33 STABLE").has_batches());
        assert!(info("").has_batches());
    }

    #[test]
    fn tween_names_match_the_server() {
        assert_eq!(Tween::ALL.len(), 42);
        assert_eq!(Tween::OutInBack.as_str(), "EASEOUTINTBACK");
        for tween in Tween::ALL {
            let name = tween.as_str();
            assert!(name == "LINEAR" || name.starts_with("EASE"), "{name}");
        }
    }
}
