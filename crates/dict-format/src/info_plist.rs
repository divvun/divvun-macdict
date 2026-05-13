//! `Info.plist` and `customized_template.plist` generation.
//!
//! Two flavours emitted:
//!
//! 1. **`customized_template.plist`** — input to `IDXCreateDictionaryPackage`.
//!    Contains the full `IDXDictionaryIndexes` schema + bundle metadata.
//!    Apple's IDX writes `Contents/Info.plist` from this template.
//! 2. **Info.plist post-tweak** — after IDX writes Info.plist, we flip every
//!    `IDXIndexWritable` from `true` to `false` (matches DDK's `make_readonly.pl`
//!    final step). Without this, Dictionary.app renders an empty entry body
//!    even though search hits land on the right `<d:entry>`.

use std::io::{self, Write};
use std::path::Path;

/// Format-flavour properties read from `Contents/Info.plist`.
#[derive(Debug, Clone)]
pub struct AppleDictProperties {
    pub format_version: i64,
    pub body_compression_type: u8,
    pub body_has_sections: bool,
    pub key_text_compression_type: u8,
    pub key_text_fixed_fields: Vec<String>,
    pub key_text_variable_fields: Vec<String>,
    pub css_name: Option<String>,
}

impl AppleDictProperties {
    /// Schema we emit in our customized_template.plist. Matches DDK 10.5
    /// defaults: format v1, body compression type 1, body_has_sections=false,
    /// 5 variable fields (DCSKeyword/DCSHeadword/DCSEntryTitle/DCSAnchor/DCSYomiWord).
    pub fn minimal() -> Self {
        Self {
            format_version: 1,
            body_compression_type: 1,
            body_has_sections: false,
            key_text_compression_type: 0,
            key_text_fixed_fields: vec!["DCSPrivateFlag".into()],
            key_text_variable_fields: vec![
                "DCSKeyword".into(),
                "DCSHeadword".into(),
                "DCSEntryTitle".into(),
                "DCSAnchor".into(),
                "DCSYomiWord".into(),
            ],
            css_name: Some("DefaultStyle.css".into()),
        }
    }
}

/// Top-level bundle metadata.
#[derive(Debug, Clone)]
pub struct BundleMetadata {
    pub display_name: String,
    pub bundle_identifier: String,
    pub copyright: Option<String>,
    pub manufacturer: Option<String>,
    pub source_lang: String,
    pub target_lang: String,
    pub apple_dict: AppleDictProperties,
}

/// Write the `customized_template.plist` content. Feed this file to
/// `IDXCreateDictionaryPackage` (it loads it, then writes Contents/Info.plist
/// based on the template). The schema mirrors what
/// `~/Dictionary Development Kit/bin/generate_dict_template.sh` produces with
/// default flags (10.5 format, compression type 1).
pub fn write_customized_template_plist<W: Write>(
    out: &mut W,
    meta: &BundleMetadata,
) -> io::Result<()> {
    let css = meta
        .apple_dict
        .css_name
        .as_deref()
        .unwrap_or("DefaultStyle.css");
    let css_x = escape_xml(css);
    let copyright = meta
        .copyright
        .as_deref()
        .map(escape_xml)
        .unwrap_or_default();
    let manufacturer = meta
        .manufacturer
        .as_deref()
        .map(escape_xml)
        .unwrap_or_default();
    let display_name = escape_xml(&meta.display_name);
    let bundle_id = escape_xml(&meta.bundle_identifier);
    let source_lang = escape_xml(&meta.source_lang);

    let body_data_size = if meta.apple_dict.body_has_sections {
        8
    } else {
        4
    };

    let mut s = String::new();
    s.push_str(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n",
    );

    s.push_str(&format!(
        "\t<key>CFBundleInfoDictionaryVersion</key>\n\t<string>6.0</string>\n\
         \t<key>CFBundleDevelopmentRegion</key>\n\t<string>{source_lang}</string>\n\
         \t<key>CFBundleIdentifier</key>\n\t<string>{bundle_id}</string>\n\
         \t<key>CFBundleName</key>\n\t<string>{display_name}</string>\n\
         \t<key>CFBundleShortVersionString</key>\n\t<string>0.1</string>\n",
    ));
    if !copyright.is_empty() {
        s.push_str(&format!(
            "\t<key>DCSDictionaryCopyright</key>\n\t<string>{copyright}</string>\n"
        ));
    }
    if !manufacturer.is_empty() {
        s.push_str(&format!(
            "\t<key>DCSDictionaryManufacturerName</key>\n\t<string>{manufacturer}</string>\n"
        ));
    }
    s.push_str(&format!(
        "\t<key>DCSDictionaryCSS</key>\n\t<string>{css_x}</string>\n"
    ));

    s.push_str("\t<key>IDXDictionaryIndexes</key>\n\t<array>\n");

    // Index 0: DCSKeywordIndex (Trie) → KeyText.{index,data}
    s.push_str(&format!(
        "\t\t<dict>\n\
         \t\t\t<key>IDXIndexAccessMethod</key>\n\t\t\t<string>com.apple.TrieAccessMethod</string>\n\
         \t\t\t<key>IDXIndexBigEndian</key>\n\t\t\t<false/>\n\
         \t\t\t<key>IDXIndexDataFields</key>\n\t\t\t<dict>\n\
         \t\t\t\t<key>IDXExternalDataFields</key>\n\t\t\t\t<array>\n\
         \t\t\t\t\t<dict>\n\
         \t\t\t\t\t\t<key>IDXDataFieldName</key>\n\t\t\t\t\t\t<string>DCSExternalBodyID</string>\n\
         \t\t\t\t\t\t<key>IDXDataSize</key>\n\t\t\t\t\t\t<integer>{body_data_size}</integer>\n\
         \t\t\t\t\t\t<key>IDXIndexName</key>\n\t\t\t\t\t\t<string>DCSBodyDataIndex</string>\n\
         \t\t\t\t\t</dict>\n\t\t\t\t</array>\n",
    ));
    if !meta.apple_dict.key_text_fixed_fields.is_empty() {
        s.push_str("\t\t\t\t<key>IDXFixedDataFields</key>\n\t\t\t\t<array>\n");
        for name in &meta.apple_dict.key_text_fixed_fields {
            let n = escape_xml(name);
            s.push_str(&format!(
                "\t\t\t\t\t<dict>\n\
                 \t\t\t\t\t\t<key>IDXDataFieldName</key>\n\t\t\t\t\t\t<string>{n}</string>\n\
                 \t\t\t\t\t\t<key>IDXDataSize</key>\n\t\t\t\t\t\t<integer>2</integer>\n\
                 \t\t\t\t\t</dict>\n",
            ));
        }
        s.push_str("\t\t\t\t</array>\n");
    }
    s.push_str("\t\t\t\t<key>IDXVariableDataFields</key>\n\t\t\t\t<array>\n");
    for name in &meta.apple_dict.key_text_variable_fields {
        let n = escape_xml(name);
        s.push_str(&format!(
            "\t\t\t\t\t<dict>\n\
             \t\t\t\t\t\t<key>IDXDataFieldName</key>\n\t\t\t\t\t\t<string>{n}</string>\n\
             \t\t\t\t\t\t<key>IDXDataSizeLength</key>\n\t\t\t\t\t\t<integer>2</integer>\n\
             \t\t\t\t\t</dict>\n",
        ));
    }
    s.push_str("\t\t\t\t</array>\n\t\t\t</dict>\n");
    s.push_str(
        "\t\t\t<key>IDXIndexDataSizeLength</key>\n\t\t\t<integer>2</integer>\n\
         \t\t\t<key>IDXIndexKeyMatchingMethods</key>\n\t\t\t<array>\n\
         \t\t\t\t<string>IDXExactMatch</string>\n\
         \t\t\t\t<string>IDXPrefixMatch</string>\n\
         \t\t\t\t<string>IDXCommonPrefixMatch</string>\n\
         \t\t\t\t<string>IDXWildcardMatch</string>\n\
         \t\t\t\t<string>IDXAllMatch</string>\n\
         \t\t\t</array>\n\
         \t\t\t<key>IDXIndexName</key>\n\t\t\t<string>DCSKeywordIndex</string>\n\
         \t\t\t<key>IDXIndexPath</key>\n\t\t\t<string>KeyText.index</string>\n\
         \t\t\t<key>IDXIndexSupportDataID</key>\n\t\t\t<false/>\n\
         \t\t\t<key>IDXIndexWritable</key>\n\t\t\t<true/>\n\
         \t\t\t<key>TrieAuxiliaryDataOptions</key>\n\t\t\t<dict>\n\
         \t\t\t\t<key>IDXIndexPath</key>\n\t\t\t\t<string>KeyText.data</string>\n\
         \t\t\t</dict>\n\
         \t\t</dict>\n",
    );

    // Index 1: DCSReferenceIndex (Trie) → EntryID.{index,data}
    s.push_str(&format!(
        "\t\t<dict>\n\
         \t\t\t<key>IDXIndexAccessMethod</key>\n\t\t\t<string>com.apple.TrieAccessMethod</string>\n\
         \t\t\t<key>IDXIndexBigEndian</key>\n\t\t\t<false/>\n\
         \t\t\t<key>IDXIndexDataFields</key>\n\t\t\t<dict>\n\
         \t\t\t\t<key>IDXExternalDataFields</key>\n\t\t\t\t<array>\n\
         \t\t\t\t\t<dict>\n\
         \t\t\t\t\t\t<key>IDXDataFieldName</key>\n\t\t\t\t\t\t<string>DCSExternalBodyID</string>\n\
         \t\t\t\t\t\t<key>IDXDataSize</key>\n\t\t\t\t\t\t<integer>{body_data_size}</integer>\n\
         \t\t\t\t\t\t<key>IDXIndexName</key>\n\t\t\t\t\t\t<string>DCSBodyDataIndex</string>\n\
         \t\t\t\t\t</dict>\n\t\t\t\t</array>\n\t\t\t</dict>\n\
         \t\t\t<key>IDXIndexDataSizeLength</key>\n\t\t\t<integer>2</integer>\n\
         \t\t\t<key>IDXIndexKeyMatchingMethods</key>\n\t\t\t<array>\n\
         \t\t\t\t<string>IDXExactMatch</string>\n\t\t\t</array>\n\
         \t\t\t<key>IDXIndexName</key>\n\t\t\t<string>DCSReferenceIndex</string>\n\
         \t\t\t<key>IDXIndexPath</key>\n\t\t\t<string>EntryID.index</string>\n\
         \t\t\t<key>IDXIndexSupportDataID</key>\n\t\t\t<false/>\n\
         \t\t\t<key>IDXIndexWritable</key>\n\t\t\t<true/>\n\
         \t\t\t<key>TrieAuxiliaryDataOptions</key>\n\t\t\t<dict>\n\
         \t\t\t\t<key>IDXIndexPath</key>\n\t\t\t\t<string>EntryID.data</string>\n\
         \t\t\t</dict>\n\
         \t\t</dict>\n",
    ));

    // Index 2: DCSBodyDataIndex (Heap) → Body.data
    let body_compression = meta.apple_dict.body_compression_type;
    s.push_str(&format!(
        "\t\t<dict>\n\
         \t\t\t<key>IDXIndexAccessMethod</key>\n\t\t\t<string>com.apple.HeapAccessMethod</string>\n\
         \t\t\t<key>IDXIndexBigEndian</key>\n\t\t\t<false/>\n\
         \t\t\t<key>IDXIndexDataFields</key>\n\t\t\t<dict>\n\
         \t\t\t\t<key>IDXVariableDataFields</key>\n\t\t\t\t<array>\n\
         \t\t\t\t\t<dict>\n\
         \t\t\t\t\t\t<key>IDXDataFieldName</key>\n\t\t\t\t\t\t<string>DCSBodyData</string>\n\
         \t\t\t\t\t\t<key>IDXDataSizeLength</key>\n\t\t\t\t\t\t<integer>4</integer>\n\
         \t\t\t\t\t</dict>\n\t\t\t\t</array>\n\t\t\t</dict>\n\
         \t\t\t<key>IDXIndexName</key>\n\t\t\t<string>DCSBodyDataIndex</string>\n\
         \t\t\t<key>HeapDataCompressionType</key>\n\t\t\t<integer>{body_compression}</integer>\n\
         \t\t\t<key>IDXIndexPath</key>\n\t\t\t<string>Body.data</string>\n\
         \t\t\t<key>IDXIndexSupportDataID</key>\n\t\t\t<true/>\n\
         \t\t\t<key>IDXIndexWritable</key>\n\t\t\t<true/>\n\
         \t\t</dict>\n",
    ));

    s.push_str("\t</array>\n");
    s.push_str(&format!(
        "\t<key>IDXDictionaryVersion</key>\n\t<integer>{}</integer>\n\
         \t<key>DCSBuildToolVersion</key>\n\t<integer>3</integer>\n",
        meta.apple_dict.format_version
    ));
    s.push_str("</dict>\n</plist>\n");

    out.write_all(s.as_bytes())
}

/// Read an Info.plist Apple's IDX wrote, flip every `IDXIndexWritable` from
/// `true` to `false`, and write back. Mirrors `make_readonly.pl` from DDK.
/// **Required** — without this, Dictionary.app shows hits in the search list
/// but renders an empty body for each entry.
pub fn make_readonly(info_plist_path: &Path) -> std::io::Result<()> {
    // Read existing plist (may be binary or xml1; convert via plutil to xml1).
    let xml_buf = std::process::Command::new("plutil")
        .args(["-convert", "xml1", "-o", "-"])
        .arg(info_plist_path)
        .output()?;
    if !xml_buf.status.success() {
        return Err(io::Error::other(format!(
            "plutil -convert xml1 failed: {}",
            String::from_utf8_lossy(&xml_buf.stderr)
        )));
    }
    let xml = String::from_utf8(xml_buf.stdout)
        .map_err(|e| io::Error::other(format!("plutil output not utf-8: {e}")))?;

    // Replace `<key>IDXIndexWritable</key>\s*<true/>` with the false form.
    // Whitespace between key and value can be any combination of tabs/newlines.
    let needle_open = "<key>IDXIndexWritable</key>";
    let mut out = String::with_capacity(xml.len());
    let mut cursor = 0usize;
    while let Some(pos) = xml[cursor..].find(needle_open) {
        let abs = cursor + pos;
        out.push_str(&xml[cursor..abs]);
        out.push_str(needle_open);
        let after_key = abs + needle_open.len();
        // Skip whitespace.
        let mut p = after_key;
        while p < xml.len() && xml.as_bytes()[p].is_ascii_whitespace() {
            p += 1;
        }
        if xml[p..].starts_with("<true/>") {
            // Preserve whitespace pattern, replace value.
            out.push_str(&xml[after_key..p]);
            out.push_str("<false/>");
            cursor = p + "<true/>".len();
        } else {
            // Already false (or unexpected); leave as-is.
            cursor = after_key;
        }
    }
    out.push_str(&xml[cursor..]);

    // Write the modified xml back, then convert to binary1 (matches DDK output).
    std::fs::write(info_plist_path, &out)?;
    let convert = std::process::Command::new("plutil")
        .args(["-convert", "binary1"])
        .arg(info_plist_path)
        .status()?;
    if !convert.success() {
        return Err(io::Error::other("plutil -convert binary1 failed"));
    }
    Ok(())
}

fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn customized_template_well_formed() {
        let meta = BundleMetadata {
            display_name: "Sámi Test".into(),
            bundle_identifier: "no.divvun.dictionary.test".into(),
            copyright: Some("(c) 2026 Divvun".into()),
            manufacturer: Some("Divvun".into()),
            source_lang: "en".into(),
            target_lang: "en".into(),
            apple_dict: AppleDictProperties::minimal(),
        };
        let mut out = Vec::new();
        write_customized_template_plist(&mut out, &meta).unwrap();
        let s = String::from_utf8(out).unwrap();
        assert!(s.starts_with("<?xml version=\"1.0\""));
        assert!(s.contains("CFBundleName"));
        assert!(s.contains("DCSKeywordIndex"));
        assert!(s.contains("DCSReferenceIndex"));
        assert!(s.contains("DCSBodyDataIndex"));
        assert!(s.contains("HeapDataCompressionType"));
        assert!(s.contains("Sámi Test"));
        assert!(s.ends_with("</plist>\n"));
    }
}
