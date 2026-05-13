//! Top-level `.dictionary` bundle writer.
//!
//! End-to-end pipeline:
//! 1. Generate a customized_template.plist (full IDX schema + bundle metadata).
//! 2. `IDXCreateDictionaryPackage(bundle_url, template_dict)` — seeds the
//!    bundle with `Contents/Info.plist` derived from the template.
//! 3. For each entry: `IDXAddRecord` on the Body.data index, capturing the
//!    returned body_id.
//! 4. For each search key: `IDXAddRecord` on the KeyText.index index, with
//!    a record dict pointing at the previously-captured body_id.
//! 5. Write `Contents/DefaultStyle.css`.
//! 6. Run `make_readonly` on `Contents/Info.plist` (flips `IDXIndexWritable`
//!    from true → false, mirroring DDK's final `make_readonly.pl`). Without
//!    this Dictionary.app finds entries but renders empty bodies.
//!
//! The shipped binary requires no DDK on the end user's machine. CoreServices
//! is the only Apple framework needed and is part of every macOS install.

use std::fs;
use std::io::{BufWriter, Write};
use std::path::Path;

use crate::errors::{Error, Result};
use crate::info_plist::{self, BundleMetadata};
use crate::keytext_index::{self, BodyEntry, IndexRecord};

/// Mandatory namespace declaration on `<d:entry>` — without it, Dictionary.app
/// can't resolve `d:title` and renders the entry body as empty (verified
/// empirically against `idx_full_bundle_smoke`).
const D_ENTRY_NS: &str = "http://www.apple.com/DTDs/DictionaryService-1.0.rng";

/// Input to [`write_bundle`]: one entry per lemma.
#[derive(Debug, Clone)]
pub struct EntryInput {
    /// Stable id (used in `<d:entry id="…">`). Must be unique within the bundle.
    pub id: String,
    /// `d:title` — display title shown when the entry opens.
    pub title: String,
    /// Inner HTML — what goes between `<d:entry…>` and `</d:entry>`. Caller is
    /// responsible for escaping; this string is included verbatim.
    pub inner_html: String,
    /// Search keys that should resolve to this entry — typically the lemma
    /// itself plus every inflected surface form.
    pub search_keys: Vec<EntrySearchKey>,
}

/// One search key (surface form) for an entry.
#[derive(Debug, Clone)]
pub struct EntrySearchKey {
    /// What the user types. Becomes `DCSKeyword`.
    pub keyword: String,
    /// What the search-result list shows. Becomes `DCSHeadword`. Defaults to
    /// `keyword` when empty.
    pub headword: String,
}

/// Write a complete `.dictionary` bundle directory to `bundle_path`.
///
/// Creates `<bundle_path>/Contents/{Info.plist, DefaultStyle.css, Body.data,
/// KeyText.{index,data}, EntryID.{index,data}}` via Apple's `IDX*` CoreServices
/// APIs. Requires macOS — links against `CoreServices.framework`.
///
/// `bundle_path` should end with `.dictionary`.
pub fn write_bundle(
    bundle_path: &Path,
    metadata: &BundleMetadata,
    entries: &[EntryInput],
    default_style_css: &str,
) -> Result<()> {
    if entries.is_empty() {
        return Err(Error::MalformedBundle("entries cannot be empty".into()));
    }
    if let Some(parent) = bundle_path.parent() {
        fs::create_dir_all(parent).map_err(|e| Error::Io {
            path: parent.to_path_buf(),
            source: e,
        })?;
    }
    let _ = fs::remove_dir_all(bundle_path);

    // 1) Write customized_template.plist next to the bundle.
    let template_path = bundle_path.parent().unwrap_or(Path::new(".")).join(format!(
        ".customized_template.{}.{}.plist",
        metadata.bundle_identifier,
        std::process::id()
    ));
    {
        let mut f = BufWriter::new(fs::File::create(&template_path).map_err(|e| Error::Io {
            path: template_path.clone(),
            source: e,
        })?);
        info_plist::write_customized_template_plist(&mut f, metadata).map_err(|e| Error::Io {
            path: template_path.clone(),
            source: e,
        })?;
        f.flush().map_err(|e| Error::Io {
            path: template_path.clone(),
            source: e,
        })?;
    }

    // 2) IDXCreateDictionaryPackage seeds Info.plist + Contents/.
    keytext_index::create_dictionary_package(bundle_path, &template_path)
        .map_err(|e| Error::MalformedBundle(format!("create_dictionary_package: {e}")))?;
    let _ = fs::remove_file(&template_path);

    // 3) Write Body.data entries via IDX.
    let body_entries: Vec<BodyEntry> = entries
        .iter()
        .map(|e| BodyEntry {
            bytes: render_entry_html(&e.id, &e.title, &e.inner_html).into_bytes(),
        })
        .collect();
    let body_ids = keytext_index::build_body(bundle_path, &body_entries)
        .map_err(|e| Error::MalformedBundle(format!("build_body: {e}")))?;
    debug_assert_eq!(body_ids.len(), entries.len());

    // 4) Write KeyText records — flatten search keys, point at body_ids.
    let mut records = Vec::<IndexRecord>::new();
    for (entry, body_id) in entries.iter().zip(body_ids.iter()) {
        for sk in &entry.search_keys {
            records.push(IndexRecord {
                key_text: sk.keyword.clone(),
                body_id: *body_id as i64,
                flags: 0,
                title: if sk.headword.is_empty() {
                    sk.keyword.clone()
                } else {
                    sk.headword.clone()
                },
                anchor: String::new(),
                yomi: String::new(),
                entry_title: entry.title.clone(),
            });
        }
    }
    keytext_index::build_index(bundle_path, "KeyText.index", &records)
        .map_err(|e| Error::MalformedBundle(format!("build_index(KeyText): {e}")))?;

    // 5) Write CSS.
    let css_path = bundle_path.join("Contents").join("DefaultStyle.css");
    fs::write(&css_path, default_style_css).map_err(|e| Error::Io {
        path: css_path,
        source: e,
    })?;

    // 6) make_readonly: flip IDXIndexWritable to false in Info.plist.
    let info_plist_path = bundle_path.join("Contents").join("Info.plist");
    info_plist::make_readonly(&info_plist_path).map_err(|e| Error::Io {
        path: info_plist_path,
        source: e,
    })?;

    Ok(())
}

/// Render `<d:entry xmlns:d="…" id="…" d:title="…">{inner}</d:entry>\n`.
/// The namespace declaration is required — see [`D_ENTRY_NS`].
fn render_entry_html(id: &str, title: &str, inner: &str) -> String {
    let mut out = String::with_capacity(64 + inner.len());
    out.push_str("<d:entry xmlns:d=\"");
    out.push_str(D_ENTRY_NS);
    out.push_str("\" id=\"");
    escape_attr(id, &mut out);
    out.push_str("\" d:title=\"");
    escape_attr(title, &mut out);
    out.push_str("\">");
    out.push_str(inner);
    out.push_str("</d:entry>\n");
    out
}

/// Escape `&`, `<`, `"` in attribute values (single-quoted attrs aren't used here).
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

/// Escape `&`, `<`, `>` in entry-body text.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::info_plist::AppleDictProperties;

    #[test]
    fn render_entry_includes_namespace() {
        let html = render_entry_html("e1", "hello", "<h1>hello</h1>");
        assert!(html.starts_with("<d:entry xmlns:d=\""));
        assert!(html.contains("id=\"e1\""));
        assert!(html.contains("d:title=\"hello\""));
        assert!(html.contains("<h1>hello</h1>"));
        assert!(html.ends_with("</d:entry>\n"));
    }

    #[test]
    fn render_entry_escapes_attrs() {
        let html = render_entry_html(r#"a"&<b"#, r#""quoted""#, "x");
        assert!(html.contains("id=\"a&quot;&amp;&lt;b\""));
        assert!(html.contains("d:title=\"&quot;quoted&quot;\""));
    }

    #[test]
    #[ignore = "uses CoreServices; produces a bundle in temp"]
    fn write_bundle_end_to_end() {
        let bundle =
            std::env::temp_dir().join(format!("idx-bundle-{}.dictionary", std::process::id()));
        let _ = std::fs::remove_dir_all(&bundle);

        let meta = BundleMetadata {
            display_name: "Sámi Test".into(),
            bundle_identifier: "no.divvun.dictionary.test".into(),
            copyright: Some("(c) 2026 Divvun".into()),
            manufacturer: Some("Divvun".into()),
            source_lang: "se".into(),
            target_lang: "nb".into(),
            apple_dict: AppleDictProperties::minimal(),
        };
        let entries = vec![EntryInput {
            id: "die_dahit".into(),
            title: "dieđihit".into(),
            inner_html: "<h1>dieđihit</h1><p><i>verb</i> — to inform, to give notice.</p>".into(),
            search_keys: vec![
                EntrySearchKey {
                    keyword: "dieđihit".into(),
                    headword: String::new(),
                },
                EntrySearchKey {
                    keyword: "dieđiheami".into(),
                    headword: "dieđiheami (Action/Acc/Sg of dieđihit)".into(),
                },
                EntrySearchKey {
                    keyword: "dieđihuvvon".into(),
                    headword: "dieđihuvvon (Pass/PrfPrc of dieđihit)".into(),
                },
            ],
        }];

        write_bundle(
            &bundle,
            &meta,
            &entries,
            "@charset \"UTF-8\";\nbody { font-family: -apple-system, sans-serif; }\nh1 { font-size: 1.4em; }\n",
        )
        .expect("write_bundle");

        // Sanity-check files
        let contents = bundle.join("Contents");
        for f in [
            "Info.plist",
            "DefaultStyle.css",
            "Body.data",
            "KeyText.data",
            "KeyText.index",
            "EntryID.data",
            "EntryID.index",
        ] {
            assert!(contents.join(f).exists(), "missing {f}");
        }
        eprintln!(
            "INSTALL HINT: cp -R '{}' ~/Library/Dictionaries/SamiTest.dictionary",
            bundle.display()
        );
    }
}
