use std::io;
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("io error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    #[error("malformed bundle: {0}")]
    MalformedBundle(String),

    #[error("unsupported format version: {0}")]
    UnsupportedVersion(i64),

    #[error("plist error: {0}")]
    Plist(#[from] plist::Error),

    #[error("missing Info.plist key: {0}")]
    MissingInfoKey(&'static str),

    #[error("decompression error: {0}")]
    Decompress(io::Error),

    #[error("invalid utf-16 in keytext data")]
    InvalidUtf16,
}

pub type Result<T> = std::result::Result<T, Error>;
