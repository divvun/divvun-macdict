//! `KeyText.data` — surface-form / morphology records.
//!
//! Format anchored in `docs/format.md` and pyglossary's reader (`reader.py:501-602`).
//!
//! ## Layout (uncompressed, minimum-schema flavour we emit)
//!
//! `key_text_compression_type = 0`, `body_has_sections = false`,
//! `IDXFixedDataFields = []`, `IDXVariableDataFields = [DCSKeyword, DCSHeadword]`.
//!
//! ```text
//! 0x00..0x40   universal zero header
//! 0x40..0x44   limit : u32 LE
//! 0x44..       section payload
//! ```
//!
//! Each section in the payload:
//!
//! ```text
//! +0x00  next_section_jump : i32 LE   // section advance = next_section_jump + 4
//! +0x04  big_len           : i32 LE   // present only when uncompressed
//! +0x08  word_form_count   : u16 LE   // number of lexeme records in this section
//!        per-lexeme records (count = word_form_count):
//!          flag            : u16 LE   // observed values 0, 22, 24, 28; we emit 0
//!          small_len       : u16 LE   // byte length of the record from this point onward
//!          article_address (4 bytes when body_has_sections=false):
//!            section_offset : u32 LE
//!          variable fields, in IDXVariableDataField order:
//!            field_byte_len  : u16 LE   // length in bytes (= 2 * char_count)
//!            field_text      : utf16le[field_byte_len]
//! ```
//!
//! Pyglossary's loop terminates when the buffer-relative section offset
//! exceeds `bufferLimit`, which equals `fileLimit` (the value at 0x40..0x44).
//! `limit = file_size - 0x40` (matches NOAD: limit `0x003dc008`,
//! file_size `4046920`, file_size - limit = `0x40`).

use byteorder::{LittleEndian, WriteBytesExt};
use std::io::{self, Write};

use crate::header;

/// One lexeme record in `KeyText.data` — a single search key (`keyword`),
/// optional display headword, and the article address it resolves to.
#[derive(Debug, Clone)]
pub struct Record {
    /// Surface form to match against user input. (`DCSKeyword`, `d:value`.)
    pub keyword: String,
    /// Display text in the search-result list. (`DCSHeadword`, `d:title`.)
    /// Defaults to `keyword` when empty.
    pub headword: String,
    /// Body.data section offset for the entry this record points at.
    pub section_offset: u32,
}

/// Write a complete `KeyText.data` file containing all records in a single
/// section. Uncompressed flavour, no DCSPrivateFlag, no body_has_sections.
pub fn write_key_text_data<W: Write>(out: &mut W, records: &[Record]) -> io::Result<()> {
    let mut record_bytes = Vec::<Vec<u8>>::with_capacity(records.len());
    for r in records {
        record_bytes.push(encode_record(r));
    }

    let total_records_bytes: usize = record_bytes.iter().map(|v| v.len()).sum();

    // Section header is 4 (next_section_jump) + 4 (big_len) + 2 (word_form_count) = 10 bytes.
    let section_payload_len = 10 + total_records_bytes;

    // Pyglossary advances `bufferOffset += next_section_jump + 4`. Setting
    // `next_section_jump = section_payload_len - 4` lands the loop at the
    // section-end exactly.
    let next_section_jump = section_payload_len as i32 - 4;

    // `big_len`: pyglossary reads and discards. Mirroring NOAD's "everything
    // after this field" interpretation = section_payload_len - 8.
    let big_len = (section_payload_len - 8) as u32;

    // `limit` is post-header file-content length (file_size - 0x40), which
    // covers the 4-byte limit field at 0x40..0x44 plus the section payload.
    let limit = (4 + section_payload_len) as u32;

    header::write_index_style_header(out, limit)?;

    out.write_i32::<LittleEndian>(next_section_jump)?;
    out.write_u32::<LittleEndian>(big_len)?;
    out.write_u16::<LittleEndian>(records.len() as u16)?;

    for buf in &record_bytes {
        out.write_all(buf)?;
    }

    Ok(())
}

fn encode_record(r: &Record) -> Vec<u8> {
    let mut variable_fields = Vec::<u8>::new();
    write_utf16_field(&mut variable_fields, &r.keyword);
    let headword = if r.headword.is_empty() {
        &r.keyword
    } else {
        &r.headword
    };
    write_utf16_field(&mut variable_fields, headword);

    // 4 (article address) + variable_fields.len() bytes follow `small_len` itself.
    let small_len = (4 + variable_fields.len()) as u16;

    let mut out = Vec::with_capacity(2 + 2 + 4 + variable_fields.len());
    out.write_u16::<LittleEndian>(0).unwrap(); // flag
    out.write_u16::<LittleEndian>(small_len).unwrap();
    out.write_u32::<LittleEndian>(r.section_offset).unwrap();
    out.extend_from_slice(&variable_fields);
    out
}

fn write_utf16_field(out: &mut Vec<u8>, s: &str) {
    let units: Vec<u16> = s.encode_utf16().collect();
    let byte_len = units.len() * 2;
    out.extend_from_slice(&(byte_len as u16).to_le_bytes());
    for u in units {
        out.extend_from_slice(&u.to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_minimal_section() {
        let records = vec![
            Record {
                keyword: "ran".into(),
                headword: "ran (run)".into(),
                section_offset: 0x20,
            },
            Record {
                keyword: "running".into(),
                headword: String::new(),
                section_offset: 0x20,
            },
        ];
        let mut out = Vec::new();
        write_key_text_data(&mut out, &records).unwrap();

        for b in &out[..0x40] {
            assert_eq!(*b, 0);
        }

        let limit = u32::from_le_bytes([out[0x40], out[0x41], out[0x42], out[0x43]]);
        assert_eq!(limit as usize + 0x40, out.len());

        let count = u16::from_le_bytes([out[0x4c], out[0x4d]]);
        assert_eq!(count, 2);
    }
}
