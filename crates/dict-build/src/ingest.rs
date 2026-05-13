//! Source-XML ingest for dict-sme-nob.
//!
//! Streams `<e>...</e>` entries out of `<source-dir>/src/*_smenob.xml` files
//! using `quick-xml`'s pull-mode reader — no DOM allocation per entry.
//!
//! The DTD lives at `<source-dir>/dtd/smenob.dtd`; we only model the subset
//! we actually emit into the macOS bundle:
//!
//! - `<e>` — entry; optional `src=` attribution
//!   - `<lg>` — lemma group; we read the first `<l pos="..">lemma</l>`
//!   - `<mg>` — meaning group (multiple per entry)
//!     - `<tg xml:lang="..">` — translation group (multiple per `<mg>`)
//!       - `<re>` — semantic restriction ("om legen", "innsekt", etc.)
//!       - `<t pos="..">` — target-language translation (multiple)
//!       - `<xg>` — example group
//!         - `<x>` — example sentence in source language (sme)
//!         - `<xt>` — example sentence in target language
//!
//! Everything else (`<lsub>`, `<mini_paradigm>`, `<sg>`, `<antg>`, `<ig>`,
//! `<dg>`) is silently dropped in v1; surface-form enumeration comes from
//! the giellaLT generator FST instead of `<mini_paradigm>`.

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use quick_xml::Reader;
use quick_xml::events::Event;
use smol_str::SmolStr;

use crate::errors::{Error, Result};

/// One source entry, lemma-keyed.
#[derive(Debug, Clone)]
pub struct DictSourceEntry {
    pub lemma: String,
    /// Part-of-speech tag from `<l pos="…">`. Sámi convention uses `N`, `V`,
    /// `A`, `Adv`, `Pron`, `Num`, `Po`, `Pr`, `Pcle`, `CC`, `CS`, `Interj`, …
    pub pos: SmolStr,
    /// `<e src="…">` attribution, when present.
    pub src_attribution: Option<SmolStr>,
    pub meaning_groups: Vec<MeaningGroup>,
    /// File this entry came from, for diagnostic IDs.
    pub source_file: PathBuf,
}

#[derive(Debug, Clone)]
pub struct MeaningGroup {
    pub translation_groups: Vec<TranslationGroup>,
}

#[derive(Debug, Clone)]
pub struct TranslationGroup {
    pub lang: SmolStr,
    pub restriction: Option<String>,
    pub targets: Vec<Translation>,
    pub examples: Vec<Example>,
}

#[derive(Debug, Clone)]
pub struct Translation {
    pub text: String,
    pub pos: Option<SmolStr>,
    /// `t_type="phrase"` etc.
    pub t_type: Option<SmolStr>,
}

#[derive(Debug, Clone)]
pub struct Example {
    pub source_lang: String,
    pub translation: String,
}

/// Walk every `*_smenob.xml` under `<source_dir>/src/` and return all parsed
/// entries. Skips `meta.xml` and any non-source ancillary files.
///
/// Returns entries in source-document order; callers can dedup/sort as needed.
pub fn ingest_source_dir(source_dir: &Path) -> Result<Vec<DictSourceEntry>> {
    let src_dir = source_dir.join("src");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&src_dir)
        .map_err(|e| Error::Io {
            path: src_dir.clone(),
            source: e,
        })?
        .filter_map(|de| de.ok())
        .map(|de| de.path())
        .filter(|p| {
            p.extension().and_then(|s| s.to_str()) == Some("xml")
                && p.file_name()
                    .and_then(|s| s.to_str())
                    .map(|s| s.ends_with("_smenob.xml"))
                    .unwrap_or(false)
        })
        .collect();
    files.sort();

    let mut all = Vec::new();
    for path in &files {
        let mut entries = parse_file(path)?;
        all.append(&mut entries);
    }
    Ok(all)
}

/// Parse a single source XML file into entries.
pub fn parse_file(path: &Path) -> Result<Vec<DictSourceEntry>> {
    let file = File::open(path).map_err(|e| Error::Io {
        path: path.to_path_buf(),
        source: e,
    })?;
    let reader = BufReader::new(file);
    let mut xml = Reader::from_reader(reader);
    xml.config_mut().trim_text(true);

    let mut entries = Vec::new();
    let mut buf = Vec::new();

    loop {
        match xml.read_event_into(&mut buf) {
            Err(e) => {
                return Err(Error::Xml {
                    path: path.to_path_buf(),
                    source: e,
                });
            }
            Ok(Event::Eof) => break,
            Ok(Event::Start(start)) if start.name().as_ref() == b"e" => {
                let src_attr = attr_text(&xml, &start, b"src")?;
                let entry = parse_entry(&mut xml, src_attr.map(SmolStr::from), path)?;
                if let Some(entry) = entry {
                    entries.push(entry);
                }
            }
            _ => {}
        }
        buf.clear();
    }
    Ok(entries)
}

/// Inside `<e>...</e>`. Consumes events up to and including the closing
/// `</e>` and returns the parsed entry — or `None` if the entry is
/// malformed (missing lemma, etc.).
fn parse_entry<R: std::io::BufRead>(
    xml: &mut Reader<R>,
    src_attribution: Option<SmolStr>,
    path: &Path,
) -> Result<Option<DictSourceEntry>> {
    let mut buf = Vec::new();
    let mut lemma: Option<String> = None;
    let mut pos: Option<SmolStr> = None;
    let mut meaning_groups = Vec::new();

    loop {
        match xml.read_event_into(&mut buf) {
            Err(e) => {
                return Err(Error::Xml {
                    path: path.to_path_buf(),
                    source: e,
                });
            }
            Ok(Event::Eof) => break,
            Ok(Event::End(end)) if end.name().as_ref() == b"e" => break,
            Ok(Event::Start(start)) => match start.name().as_ref() {
                b"lg" => {
                    let (l, p) = parse_lemma_group(xml, path)?;
                    if lemma.is_none() {
                        lemma = l;
                        pos = p;
                    }
                }
                b"mg" => {
                    let mg = parse_meaning_group(xml, path)?;
                    meaning_groups.push(mg);
                }
                _ => {
                    let name = start.name().as_ref().to_vec();
                    skip_to_close(xml, &name, path)?;
                }
            },
            _ => {}
        }
        buf.clear();
    }

    let (Some(lemma), Some(pos)) = (lemma, pos) else {
        return Ok(None);
    };
    if lemma.is_empty() {
        return Ok(None);
    }
    Ok(Some(DictSourceEntry {
        lemma,
        pos,
        src_attribution,
        meaning_groups,
        source_file: path.to_path_buf(),
    }))
}

/// Inside `<lg>...</lg>`. Returns `(lemma, pos)` from the first `<l pos="…">…</l>`.
fn parse_lemma_group<R: std::io::BufRead>(
    xml: &mut Reader<R>,
    path: &Path,
) -> Result<(Option<String>, Option<SmolStr>)> {
    let mut buf = Vec::new();
    let mut lemma: Option<String> = None;
    let mut pos: Option<SmolStr> = None;

    loop {
        match xml.read_event_into(&mut buf) {
            Err(e) => {
                return Err(Error::Xml {
                    path: path.to_path_buf(),
                    source: e,
                });
            }
            Ok(Event::Eof) => break,
            Ok(Event::End(end)) if end.name().as_ref() == b"lg" => break,
            Ok(Event::Start(start)) if start.name().as_ref() == b"l" => {
                if lemma.is_none() {
                    let p = attr_text(xml, &start, b"pos")?;
                    pos = p.map(SmolStr::from);
                    lemma = Some(read_text_until_close(xml, b"l", path)?);
                } else {
                    skip_to_close(xml, b"l", path)?;
                }
            }
            Ok(Event::Start(start)) => {
                let name = start.name().as_ref().to_vec();
                skip_to_close(xml, &name, path)?;
            }
            _ => {}
        }
        buf.clear();
    }
    Ok((lemma, pos))
}

fn parse_meaning_group<R: std::io::BufRead>(
    xml: &mut Reader<R>,
    path: &Path,
) -> Result<MeaningGroup> {
    let mut buf = Vec::new();
    let mut translation_groups = Vec::new();

    loop {
        match xml.read_event_into(&mut buf) {
            Err(e) => {
                return Err(Error::Xml {
                    path: path.to_path_buf(),
                    source: e,
                });
            }
            Ok(Event::Eof) => break,
            Ok(Event::End(end)) if end.name().as_ref() == b"mg" => break,
            Ok(Event::Start(start)) if start.name().as_ref() == b"tg" => {
                let lang = attr_text(xml, &start, b"xml:lang")?
                    .map(SmolStr::from)
                    .unwrap_or_else(|| SmolStr::from(""));
                let tg = parse_translation_group(xml, lang, path)?;
                translation_groups.push(tg);
            }
            Ok(Event::Start(start)) => {
                let name = start.name().as_ref().to_vec();
                skip_to_close(xml, &name, path)?;
            }
            _ => {}
        }
        buf.clear();
    }
    Ok(MeaningGroup { translation_groups })
}

fn parse_translation_group<R: std::io::BufRead>(
    xml: &mut Reader<R>,
    lang: SmolStr,
    path: &Path,
) -> Result<TranslationGroup> {
    let mut buf = Vec::new();
    let mut restriction: Option<String> = None;
    let mut targets: Vec<Translation> = Vec::new();
    let mut examples: Vec<Example> = Vec::new();

    loop {
        match xml.read_event_into(&mut buf) {
            Err(e) => {
                return Err(Error::Xml {
                    path: path.to_path_buf(),
                    source: e,
                });
            }
            Ok(Event::Eof) => break,
            Ok(Event::End(end)) if end.name().as_ref() == b"tg" => break,
            Ok(Event::Start(start)) => match start.name().as_ref() {
                b"re" => {
                    if restriction.is_none() {
                        restriction = Some(read_text_until_close(xml, b"re", path)?);
                    } else {
                        skip_to_close(xml, b"re", path)?;
                    }
                }
                b"t" => {
                    let pos = attr_text(xml, &start, b"pos")?.map(SmolStr::from);
                    let t_type = attr_text(xml, &start, b"t_type")?.map(SmolStr::from);
                    let text = read_text_until_close(xml, b"t", path)?;
                    targets.push(Translation { text, pos, t_type });
                }
                b"xg" => {
                    if let Some(ex) = parse_example(xml, path)? {
                        examples.push(ex);
                    }
                }
                _ => {
                    let name = start.name().as_ref().to_vec();
                    skip_to_close(xml, &name, path)?;
                }
            },
            _ => {}
        }
        buf.clear();
    }

    Ok(TranslationGroup {
        lang,
        restriction,
        targets,
        examples,
    })
}

fn parse_example<R: std::io::BufRead>(xml: &mut Reader<R>, path: &Path) -> Result<Option<Example>> {
    let mut buf = Vec::new();
    let mut x: Option<String> = None;
    let mut xt: Option<String> = None;

    loop {
        match xml.read_event_into(&mut buf) {
            Err(e) => {
                return Err(Error::Xml {
                    path: path.to_path_buf(),
                    source: e,
                });
            }
            Ok(Event::Eof) => break,
            Ok(Event::End(end)) if end.name().as_ref() == b"xg" => break,
            Ok(Event::Start(start)) => match start.name().as_ref() {
                b"x" => {
                    if x.is_none() {
                        x = Some(read_text_until_close(xml, b"x", path)?);
                    } else {
                        skip_to_close(xml, b"x", path)?;
                    }
                }
                b"xt" => {
                    if xt.is_none() {
                        xt = Some(read_text_until_close(xml, b"xt", path)?);
                    } else {
                        skip_to_close(xml, b"xt", path)?;
                    }
                }
                _ => {
                    let name = start.name().as_ref().to_vec();
                    skip_to_close(xml, &name, path)?;
                }
            },
            _ => {}
        }
        buf.clear();
    }

    Ok(match (x, xt) {
        (Some(source_lang), Some(translation)) => Some(Example {
            source_lang,
            translation,
        }),
        // Examples without both halves are useless for our render; drop them.
        _ => None,
    })
}

/// Read concatenated text content until the named closing tag. Used for
/// element bodies we expect to be plain text (`<l>`, `<t>`, `<x>`, …).
fn read_text_until_close<R: std::io::BufRead>(
    xml: &mut Reader<R>,
    end_tag: &[u8],
    path: &Path,
) -> Result<String> {
    let mut buf = Vec::new();
    let mut out = String::new();
    loop {
        match xml.read_event_into(&mut buf) {
            Err(e) => {
                return Err(Error::Xml {
                    path: path.to_path_buf(),
                    source: e,
                });
            }
            Ok(Event::Eof) => break,
            Ok(Event::End(end)) if end.name().as_ref() == end_tag => break,
            Ok(Event::Text(t)) => {
                let s = t.unescape().map_err(|e| Error::Xml {
                    path: path.to_path_buf(),
                    source: e,
                })?;
                out.push_str(&s);
            }
            // Some entries embed empty inline tags or whitespace; ignore.
            _ => {}
        }
        buf.clear();
    }
    Ok(out)
}

/// Skip to the closing tag for `tag_name`, accounting for nested same-named
/// tags. Used when we hit an element we don't want to ingest.
fn skip_to_close<R: std::io::BufRead>(
    xml: &mut Reader<R>,
    tag_name: &[u8],
    path: &Path,
) -> Result<()> {
    let mut depth: usize = 1;
    let mut buf = Vec::new();
    loop {
        match xml.read_event_into(&mut buf) {
            Err(e) => {
                return Err(Error::Xml {
                    path: path.to_path_buf(),
                    source: e,
                });
            }
            Ok(Event::Eof) => break,
            Ok(Event::Start(start)) if start.name().as_ref() == tag_name => depth += 1,
            Ok(Event::End(end)) if end.name().as_ref() == tag_name => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        buf.clear();
    }
    Ok(())
}

/// Pull a UTF-8 attribute value off a `BytesStart` element by name.
/// Returns `Ok(None)` if the attribute isn't present.
fn attr_text<R: std::io::BufRead>(
    xml: &Reader<R>,
    start: &quick_xml::events::BytesStart<'_>,
    attr_name: &[u8],
) -> Result<Option<String>> {
    for attr in start.attributes() {
        let attr = attr.map_err(|e| Error::XmlAttr {
            tag: String::from_utf8_lossy(start.name().as_ref()).into_owned(),
            source: e,
        })?;
        if attr.key.as_ref() == attr_name {
            let value = attr
                .decode_and_unescape_value(xml.decoder())
                .map_err(|e| Error::Xml {
                    path: PathBuf::new(),
                    source: e,
                })?;
            return Ok(Some(value.into_owned()));
        }
    }
    Ok(None)
}
