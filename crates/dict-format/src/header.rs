//! Universal 64-byte file header shared by `Body.data`, `KeyText.{index,data}`,
//! and `EntryID.{index,data}`. All addressing inside these files is computed
//! from offset `0x40` onwards.
//!
//! There are two header flavours after the universal zeros, distinguished by
//! the eight bytes at `0x44..0x4C`:
//!
//! - **Data-style** (`Body.data`, `EntryID.data`): bytes are `00 00 00 00 FF FF FF FF`
//!   (the `(0, -1)` intpair). Payload begins at `0x60`. The `i32 LE` at
//!   `0x40..0x44` is the file's content limit.
//!
//! - **Index-style** (`KeyText.{index,data}`, `EntryID.index`): the bytes
//!   carry the first record's framing fields. Payload begins at `0x44`. The
//!   `i32 LE` at `0x40..0x44` is interpreted differently per file.

use byteorder::{LittleEndian, WriteBytesExt};
use std::io::{self, Write};

/// Length in bytes of the all-zero prefix every binary file starts with.
pub const HEADER_PAD: usize = 0x40;

/// Offset at which payload begins for "data-style" files (Body.data, EntryID.data).
pub const DATA_STYLE_PAYLOAD_OFFSET: u64 = 0x60;

/// Offset at which payload begins for "index-style" files (KeyText.*, EntryID.index).
pub const INDEX_STYLE_PAYLOAD_OFFSET: u64 = 0x44;

/// Write the data-style file header: 64 zeros, then the `limit` int, then the
/// `(0, -1)` shibboleth, then 20 bytes of trailing metadata padding to reach
/// `0x60`. We zero the trailing 20 bytes; in NOAD they carry additional
/// metadata (small ints and `-1` sentinels) of unknown purpose.
///
/// `limit` is the absolute byte offset (from the start of the file) of the end
/// of the addressable payload — typically the file size minus any trailing pad.
pub fn write_data_style_header<W: Write>(out: &mut W, limit: u32) -> io::Result<()> {
    out.write_all(&[0u8; HEADER_PAD])?;
    out.write_u32::<LittleEndian>(limit)?;
    out.write_u32::<LittleEndian>(0)?;
    out.write_i32::<LittleEndian>(-1)?;
    out.write_all(&[0u8; 20])?; // padding 0x4C..0x60
    debug_assert_eq!(HEADER_PAD as u64 + 4 + 8 + 20, DATA_STYLE_PAYLOAD_OFFSET);
    Ok(())
}

/// Write the index-style file header: 64 zeros, then the `limit` int. The
/// caller is responsible for emitting the four bytes at `0x44..0x48`
/// (typically the first section's framing field).
pub fn write_index_style_header<W: Write>(out: &mut W, limit: u32) -> io::Result<()> {
    out.write_all(&[0u8; HEADER_PAD])?;
    out.write_u32::<LittleEndian>(limit)?;
    Ok(())
}
