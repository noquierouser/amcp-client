//! Valores con nombre que aparecen en los comandos: versiones, transiciones y modos.

use std::fmt;

/// Familia de versiones de CasparCG, como las distingue `casparcg-connection`.
///
/// Solo importa para armar el texto de los comandos. Hoy la única diferencia es
/// la de 2.1, que usa otros nombres para los filtros al cargar un clip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Version {
    /// CasparCG 2.1.x
    V21,
    /// CasparCG 2.2.x
    V22,
    /// CasparCG 2.3 en adelante, incluidas 2.4 y 2.5.
    V23,
}

impl Version {
    /// La familia que se asume cuando no se sabe la versión del servidor.
    pub const DEFAULT: Version = Version::V23;

    /// Deduce la familia desde el texto que responde `VERSION`, por ejemplo
    /// `2.5.1 N/A Stable`. Devuelve `None` si la versión no está soportada
    /// (2.0 y anteriores) o si el texto no se entiende.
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

/// Lo que se sabe de la versión del servidor al que se está conectado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionInfo {
    /// Familia con la que se arman los comandos.
    pub version: Version,
    /// Texto completo que respondió el servidor. Vacío si no respondió.
    pub full_version: String,
    /// `false` si el servidor no respondió `VERSION` o respondió una versión
    /// no soportada, y `version` es solo la que se asume.
    pub detected: bool,
}

macro_rules! amcp_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident => $text:literal,)+ }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name { $($(#[$vmeta])* $variant,)+ }

        impl $name {
            /// Todas las variantes.
            pub const ALL: &'static [$name] = &[$($name::$variant,)+];

            /// El texto que se manda en el comando.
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
    /// Tipo de transición simple. El sting es aparte, ver [`Transition`].
    TransitionType {
        Cut => "CUT",
        Mix => "MIX",
        Push => "PUSH",
        Wipe => "WIPE",
        Slide => "SLIDE",
        /// Disponible en CasparCG 2.5. No está en `casparcg-connection`.
        FadeCut => "FADECUT",
        /// Disponible en CasparCG 2.5. No está en `casparcg-connection`.
        CutFade => "CUTFADE",
        /// Disponible en CasparCG 2.5. No está en `casparcg-connection`.
        VFade => "VFADE",
    }
}

amcp_enum! {
    /// Dirección de las transiciones que se mueven.
    Direction {
        Left => "LEFT",
        Right => "RIGHT",
        /// Disponible en CasparCG 2.5. No está en `casparcg-connection`.
        Up => "UP",
        /// Disponible en CasparCG 2.5. No está en `casparcg-connection`.
        Down => "DOWN",
    }
}

amcp_enum! {
    /// Curva de la animación de una transición.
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
        /// El nombre lleva una `T` de más (`OUTINT`). Así se llama en CasparCG.
        OutInBack => "EASEOUTINTBACK",
        OutBounce => "EASEOUTBOUNCE",
        InBounce => "EASEINBOUNCE",
        InOutBounce => "EASEINOUTBOUNCE",
        OutInBounce => "EASEOUTINBOUNCE",
    }
}

amcp_enum! {
    /// Cómo se ajusta un archivo o imagen al tamaño del canal. Desde CasparCG 2.5.0.
    ScaleMode {
        Stretch => "STRETCH",
        Fit => "FIT",
        Fill => "FILL",
        Original => "ORIGINAL",
        HFill => "HFILL",
        VFill => "VFILL",
    }
}

/// Transición al cargar o reproducir un clip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Transition {
    /// Corte, mezcla, empuje y las demás transiciones simples.
    Basic {
        kind: TransitionType,
        /// Duración en cuadros.
        duration: u32,
        tween: Option<Tween>,
        direction: Option<Direction>,
    },
    /// Transición con una máscara animada.
    Sting(Sting),
}

/// Parámetros de una transición de tipo sting.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sting {
    pub mask_file: String,
    pub overlay_file: Option<String>,
    /// Cuadro en que se cambia de un clip al otro (`TRIGGER_POINT`).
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

    /// Fija la curva. No tiene efecto en un sting.
    pub fn tween(mut self, value: Tween) -> Self {
        if let Transition::Basic { tween, .. } = &mut self {
            *tween = Some(value);
        }
        self
    }

    /// Fija la dirección. No tiene efecto en un sting.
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
    fn detecta_la_familia_de_version() {
        // Los mismos casos de `casparcg-connection`.
        assert_eq!(Version::detect("2.1.0.f207a33 STABLE"), Some(Version::V21));
        assert_eq!(Version::detect("2.2.0 66a9e3e2 Stable"), Some(Version::V22));
        assert_eq!(Version::detect("2.3.0 N/A Stable"), Some(Version::V23));
        assert_eq!(Version::detect("2.0.7.e9fc25a Stable"), None);
        assert_eq!(Version::detect("2.4.0 N/A Stable"), Some(Version::V23));
        // Respuesta real de un CasparCG 2.5.1.
        assert_eq!(Version::detect("2.5.1 N/A Stable"), Some(Version::V23));
        assert_eq!(Version::detect("3.0.0"), Some(Version::V23));
        assert_eq!(Version::detect("1.8.0"), None);
        assert_eq!(Version::detect(""), None);
        assert_eq!(Version::detect("no es una versión"), None);
    }

    #[test]
    fn las_familias_se_ordenan() {
        assert!(Version::V21 < Version::V22 && Version::V22 < Version::V23);
    }

    #[test]
    fn nombres_de_tween_son_los_del_servidor() {
        assert_eq!(Tween::ALL.len(), 42);
        assert_eq!(Tween::OutInBack.as_str(), "EASEOUTINTBACK");
        for tween in Tween::ALL {
            let name = tween.as_str();
            assert!(name == "LINEAR" || name.starts_with("EASE"), "{name}");
        }
    }
}
