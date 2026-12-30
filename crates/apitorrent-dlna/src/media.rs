//! Which files are media, by their ending, and what players are told about each kind.

/// What a file is to a player.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Video,
    Audio,
    Image,
    /// Shown with a film, and never by itself.
    Subtitle,
}

/// A file's kind, and its MIME type as players expect it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Type {
    pub kind: Kind,
    pub mime: &'static str,
}

/// A film in the container that most players know.
pub const MP4: Type = Type {
    kind: Kind::Video,
    mime: "video/mp4",
};

/// [`Kind::features`] of a film that was put into another container: `CI=1`.
pub const CONVERTED: &str =
    "DLNA.ORG_OP=01;DLNA.ORG_CI=1;DLNA.ORG_FLAGS=01700000000000000000000000000000";

/// The endings of each type.
const TYPES: &[(Kind, &str, &[&str])] = &[
    (Kind::Video, "video/mp4", &["mp4", "m4v"]),
    (Kind::Video, "video/x-matroska", &["mkv"]),
    (Kind::Video, "video/webm", &["webm"]),
    (Kind::Video, "video/quicktime", &["mov"]),
    (Kind::Video, "video/x-msvideo", &["avi", "divx"]),
    (Kind::Video, "video/mp2t", &["ts", "m2ts", "mts"]),
    (Kind::Video, "video/mpeg", &["mpg", "mpeg", "vob"]),
    (Kind::Video, "video/x-ms-wmv", &["wmv"]),
    (Kind::Video, "video/x-flv", &["flv"]),
    (Kind::Video, "video/ogg", &["ogv"]),
    (Kind::Video, "video/3gpp", &["3gp"]),
    (Kind::Audio, "audio/mpeg", &["mp3"]),
    (Kind::Audio, "audio/mp4", &["m4a", "m4b"]),
    (Kind::Audio, "audio/aac", &["aac"]),
    (Kind::Audio, "audio/flac", &["flac"]),
    (Kind::Audio, "audio/ogg", &["ogg", "oga", "opus"]),
    (Kind::Audio, "audio/wav", &["wav"]),
    (Kind::Audio, "audio/x-ms-wma", &["wma"]),
    (Kind::Audio, "audio/aiff", &["aif", "aiff"]),
    (Kind::Audio, "audio/x-matroska", &["mka"]),
    (Kind::Image, "image/jpeg", &["jpg", "jpeg"]),
    (Kind::Image, "image/png", &["png"]),
    (Kind::Image, "image/gif", &["gif"]),
    (Kind::Image, "image/webp", &["webp"]),
    (Kind::Image, "image/bmp", &["bmp"]),
    (Kind::Image, "image/tiff", &["tif", "tiff"]),
    (Kind::Subtitle, "text/srt", &["srt"]),
    (Kind::Subtitle, "text/vtt", &["vtt"]),
    (Kind::Subtitle, "text/x-ssa", &["ass", "ssa"]),
    (Kind::Subtitle, "application/smil", &["smi"]),
    (Kind::Subtitle, "text/x-microdvd", &["sub"]),
];

/// What a file with this ending is (without the dot, in any case); `None` when it isn't media.
pub fn media_type(ending: &str) -> Option<Type> {
    TYPES
        .iter()
        .find(|(_, _, endings)| endings.iter().any(|e| e.eq_ignore_ascii_case(ending)))
        .map(|&(kind, mime, _)| Type { kind, mime })
}

/// Everything the server can send, as `ConnectionManager` lists it.
pub fn source_protocols() -> String {
    TYPES
        .iter()
        .map(|(_, mime, _)| format!("http-get:*:{mime}:*"))
        .collect::<Vec<_>>()
        .join(",")
}

impl Kind {
    /// The UPnP class of an item of this kind.
    pub fn class(self) -> &'static str {
        match self {
            Self::Video => "object.item.videoItem",
            Self::Audio => "object.item.audioItem.musicTrack",
            Self::Image => "object.item.imageItem.photo",
            Self::Subtitle => "object.item.textItem",
        }
    }

    /// How it is sent: played as it comes, or fetched whole and then shown.
    pub fn transfer_mode(self) -> &'static str {
        match self {
            Self::Video | Self::Audio => "Streaming",
            Self::Image | Self::Subtitle => "Interactive",
        }
    }

    /// `contentFeatures.dlna.org`, which is also the fourth part of a `protocolInfo`: it can be
    /// read from any byte on (`OP=01`), it is the original (`CI=0`), and it is sent as
    /// [`Self::transfer_mode`] or in the background, also after a pause.
    pub fn features(self) -> &'static str {
        match self {
            Self::Video | Self::Audio => {
                "DLNA.ORG_OP=01;DLNA.ORG_CI=0;DLNA.ORG_FLAGS=01700000000000000000000000000000"
            }
            Self::Image | Self::Subtitle => {
                "DLNA.ORG_OP=01;DLNA.ORG_CI=0;DLNA.ORG_FLAGS=00f00000000000000000000000000000"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endings() {
        assert_eq!(media_type("MKV").unwrap().kind, Kind::Video);
        assert_eq!(media_type("Jpeg").unwrap().mime, "image/jpeg");
        for other in ["", "nfo", "exe", "html", "svg", "torrent"] {
            assert_eq!(media_type(other), None, "{other}");
        }
    }
}
