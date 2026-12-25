/// Why a `.torrent` file or info dictionary was rejected.
use apitorrent_text::{Text, text};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", self.text())]
pub enum MetainfoError {
    Bencode(#[from] apitorrent_bencode::Error),
    NotADictionary,
    MissingInfo,
    Field(&'static str),
    InvalidPieceLength(i64),
    InvalidLength { path: String, length: i64 },
    UnsupportedVersion(i64),
    UnalignedPieces,
    PieceCountMismatch { expected: u64, found: u64 },
    NoFiles,
    TooManyFiles(usize),
    TooManyPieces(u64),
    TooLarge(u64),
    FileTree(String),
    MissingPiecesRoot(String),
    InconsistentFileRoots,
    InconsistentHybrid(String),
    InvalidPadFile(String),
    InvalidPieceLayer(String),
    InvalidSymlink(String),
}

impl MetainfoError {
    /// What to tell a person.
    pub fn text(&self) -> Text {
        match self {
            Self::Bencode(why) => text!("invalid bencoding"; why),
            Self::NotADictionary => text!("the torrent is not a dictionary"),
            Self::MissingInfo => text!("missing or invalid `info` dictionary"),
            Self::Field(field) => text!("missing or invalid `{field}`", field),
            Self::InvalidPieceLength(number) => {
                text!("invalid piece length {length}", length = number)
            }
            Self::InvalidLength { path, length } => {
                text!("invalid length {length} for `{path}`", length, path)
            }
            Self::UnsupportedVersion(number) => {
                text!("unsupported meta version {version}", version = number)
            }
            Self::UnalignedPieces => text!("`pieces` is not a whole number of SHA-1 hashes"),
            Self::PieceCountMismatch { expected, found } => text!(
                "expected {expected} piece hashes, found {found}",
                expected,
                found
            ),
            Self::NoFiles => text!("the torrent has no files"),
            Self::TooManyFiles(count) => text!("the torrent has more than {count} files", count),
            Self::TooManyPieces(count) => text!("the torrent has more than {count} pieces", count),
            Self::TooLarge(count) => text!("the torrent's total size exceeds {count} bytes", count),
            Self::FileTree(why) => text!("invalid file tree"; why),
            Self::MissingPiecesRoot(file) => text!("`{file}` has no valid `pieces root`", file),
            Self::InconsistentFileRoots => {
                text!("two files share a `pieces root` but differ in length")
            }
            Self::InconsistentHybrid(why) => text!("v1 and v2 file lists disagree"; why),
            Self::InvalidPadFile(why) => text!("invalid pad file"; why),
            Self::InvalidPieceLayer(why) => text!("invalid piece layer"; why),
            Self::InvalidSymlink(file) => text!("invalid symlink target for `{file}`", file),
        }
    }
}

apitorrent_text::told!(MetainfoError);
