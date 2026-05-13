use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("io on '{}': {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("xml parse error in '{}': {source}", path.display())]
    Xml {
        path: PathBuf,
        #[source]
        source: quick_xml::Error,
    },

    #[error("xml attribute error on <{tag}>: {source}")]
    XmlAttr {
        tag: String,
        #[source]
        source: quick_xml::events::attributes::AttrError,
    },

    #[error("transducer load error: {0}")]
    Transducer(String),

    #[error(transparent)]
    Format(#[from] dict_format::Error),
}

pub type Result<T> = std::result::Result<T, Error>;
