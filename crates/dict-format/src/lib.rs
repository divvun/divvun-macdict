#![deny(unsafe_code)]

pub mod body;
pub mod bundle;
pub mod entryid;
pub mod errors;
pub mod header;
pub mod info_plist;
pub mod keytext;

#[cfg(target_os = "macos")]
pub mod keytext_index;

pub use bundle::{EntryInput, EntrySearchKey, write_bundle};
pub use errors::{Error, Result};
pub use info_plist::{AppleDictProperties, BundleMetadata};
