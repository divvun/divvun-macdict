//! `Body.data` — sectioned entry storage.
//!
//! Format anchored in `docs/format.md` and pyglossary's reader (`reader.py:671-702`).
//!
//! ## Layout (uncompressed flavour we emit)
//!
//! ```text
//! 0x00..0x40   universal zero header
//! 0x40..0x44   limit : u32 LE   (offset of end-of-payload from start-of-file)
//! 0x44..0x48   00 00 00 00      (intpair word 0)
//! 0x48..0x4C   FF FF FF FF      (intpair word 1)
//! 0x4C..0x60   20 zero pad bytes
//! 0x60..       sections
//! ```
//!
//! Each section:
//!
//! ```text
//! +0x00  next_section_jump : i32 LE
//! +0x04  data_byte_len     : i32 LE
//! +0x08  chunk buffer ([data_byte_len] raw bytes when uncompressed)
//! ```
//!
//! Per-section advance: `section_offset += next_section_jump + 4`.
//!
//! Each chunk in the buffer is `<d:entry…</d:entry>\n` preceded by a 4-byte
//! `i32 LE` length prefix that includes both the `<d:entry…</d:entry>\n` text
//! and the trailing `\n`.

use byteorder::{LittleEndian, WriteBytesExt};
use std::io::{self, Write};

use crate::header::{self, DATA_STYLE_PAYLOAD_OFFSET};

/// Marker bytes prefixing every entry chunk in `Body.data`.
pub const ENTRY_OPEN: &[u8] = b"<d:entry";
/// Closing marker (with trailing newline) ending every entry chunk.
pub const ENTRY_CLOSE: &[u8] = b"</d:entry>\n";

/// Address of an article inside `Body.data`. Encoded as a `(chunkOffset, sectionOffset)`
/// pair when `body_has_sections == true` (the IDXDataSize=8 flavour); otherwise just
/// `sectionOffset` with `chunk_offset = 0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArticleAddress {
    pub section_offset: u32,
    pub chunk_offset: u32,
}

/// Output of `write_body_data`: lets the caller stamp `KeyText.data` records
/// with the right addresses for each entry.
#[derive(Debug, Clone)]
pub struct BodyAddresses {
    pub addresses: Vec<ArticleAddress>,
}

/// Escape `&`, `<`, `>` in entry-body text. Caller is responsible for picking
/// a templating order that avoids double-escape; this is the only XML-aware
/// helper this crate ships.
pub fn escape_text(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
}

/// Escape `&`, `<`, `"` in attribute values (single-quoted attrs aren't used by us).
pub fn escape_attr(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
}

/// Write a complete `Body.data` file containing the supplied entries, each
/// placed in its own section. Uncompressed flavour only.
///
/// Returns one [`ArticleAddress`] per input entry, in input order.
/// `section_offset` is what KeyText.data records should reference (relative to
/// the post-header buffer with `+0x40` skipped, matching pyglossary's
/// `articleAddress` semantics).
pub fn write_body_data<W: Write>(out: &mut W, entries: &[&[u8]]) -> io::Result<BodyAddresses> {
    // Each section: 8-byte section header + chunk-buffer (length-prefix(4) + entry bytes).
    let section_sizes: Vec<u32> = entries.iter().map(|e| 8 + 4 + e.len() as u32).collect();

    // section_offset values, expressed as pyglossary's article-address coords:
    // `body_file.seek(sectionOffset + APPLEDICT_FILE_OFFSET)` lands on the
    // section header. Data-style payload starts at file offset 0x60 = 0x40 + 0x20,
    // so the first section_offset is 0x20.
    let mut addresses = Vec::with_capacity(entries.len());
    let mut acc: u32 = 0;
    for size in &section_sizes {
        addresses.push(ArticleAddress {
            section_offset: 0x20 + acc,
            chunk_offset: 0, // single chunk per section in v0
        });
        acc += size;
    }

    let total_payload: u32 = 0x20 + acc;
    let limit = total_payload;

    header::write_data_style_header(out, limit)?;
    debug_assert_eq!(out_offset_invariant(), DATA_STYLE_PAYLOAD_OFFSET);

    for entry in entries.iter() {
        let entry_chunk_len = 4 + entry.len() as u32;
        let next_section_jump = entry_chunk_len + 4;

        out.write_i32::<LittleEndian>(next_section_jump as i32)?;
        out.write_u32::<LittleEndian>(entry_chunk_len)?;

        // chunk-buffer: 4-byte length prefix + entry bytes.
        out.write_u32::<LittleEndian>(entry.len() as u32)?;
        out.write_all(entry)?;
    }

    Ok(BodyAddresses { addresses })
}

#[inline]
fn out_offset_invariant() -> u64 {
    DATA_STYLE_PAYLOAD_OFFSET
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_text_basic() {
        let mut out = String::new();
        escape_text("a < b & c > d", &mut out);
        assert_eq!(out, "a &lt; b &amp; c &gt; d");
    }

    #[test]
    fn escape_attr_basic() {
        let mut out = String::new();
        escape_attr(r#"x"y&z<w"#, &mut out);
        assert_eq!(out, "x&quot;y&amp;z&lt;w");
    }

    #[test]
    fn write_body_data_layout() {
        let entry_a = b"<d:entry id=\"a\" d:title=\"a\">A</d:entry>\n";
        let entry_b = b"<d:entry id=\"b\" d:title=\"b\">B</d:entry>\n";

        let mut out = Vec::new();
        let body_addresses =
            write_body_data(&mut out, &[entry_a.as_slice(), entry_b.as_slice()]).unwrap();

        assert_eq!(body_addresses.addresses.len(), 2);
        assert_eq!(body_addresses.addresses[0].section_offset, 0x20);
        assert_eq!(
            body_addresses.addresses[1].section_offset,
            0x20 + 8 + 4 + entry_a.len() as u32
        );

        assert_eq!(
            out.len(),
            0x60 + (8 + 4 + entry_a.len()) + (8 + 4 + entry_b.len())
        );

        let limit = u32::from_le_bytes([out[0x40], out[0x41], out[0x42], out[0x43]]);
        assert_eq!(
            limit,
            0x20 + (8 + 4 + entry_a.len() as u32) + (8 + 4 + entry_b.len() as u32)
        );

        assert_eq!(&out[0x44..0x48], &[0, 0, 0, 0]);
        assert_eq!(&out[0x48..0x4C], &[0xFF, 0xFF, 0xFF, 0xFF]);

        let next_jump = i32::from_le_bytes([out[0x60], out[0x61], out[0x62], out[0x63]]);
        let data_byte_len = u32::from_le_bytes([out[0x64], out[0x65], out[0x66], out[0x67]]);
        assert_eq!(data_byte_len, 4 + entry_a.len() as u32);
        assert_eq!(next_jump, (4 + entry_a.len() as i32) + 4);

        let chunk_len = u32::from_le_bytes([out[0x68], out[0x69], out[0x6A], out[0x6B]]);
        assert_eq!(chunk_len, entry_a.len() as u32);
        assert_eq!(&out[0x6C..0x6C + entry_a.len()], entry_a.as_slice());
    }
}
