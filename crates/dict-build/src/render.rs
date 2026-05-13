//! Per-lemma `<d:entry>` rendering — `DictSourceEntry` + enumerated surface
//! forms in, [`EntryInput`] out.
//!
//! The HTML body shape mirrors `dict-sme-nob/scripts/smenob2macdict.xsl`:
//!
//! ```text
//! <h1>{lemma}</h1>
//! <ol>
//!   <li>                                 // per <mg>
//!     [<i>{re}</i> ]{t}, {t}, …          // per <tg> (filtered to nob)
//!     <div><i><b>{x}</b></i> — {xt}</div>// per <xg>
//!   </li>
//!   …
//! </ol>
//! [<small>source: {src}</small>]
//! ```
//!
//! Entry IDs follow `{lemma}_{pos_lower}` with a deterministic homonym
//! disambiguation suffix (`_2`, `_3`, …) when the same `(lemma, pos)` pair
//! appears more than once across the source files.
//!
//! Search keys: lemma always included, plus every surface form returned by
//! the FST enumerator. Headword for surface forms is
//! `"{surface} ({analysis})"` so the result list shows the morphology
//! without any runtime tricks.

use std::collections::HashMap;

use dict_format::bundle::escape_text;
use dict_format::{EntryInput, EntrySearchKey};

use crate::enumerate::SurfaceForm;
use crate::ingest::{DictSourceEntry, MeaningGroup, TranslationGroup};

/// Configuration for the renderer.
#[derive(Debug, Clone)]
pub struct RenderOpts {
    /// Translation-group `xml:lang` values to keep. For the v1 sme→nob
    /// bundle, `["nob"]`. Other languages get dropped silently.
    pub keep_langs: Vec<String>,
}

impl Default for RenderOpts {
    fn default() -> Self {
        Self {
            keep_langs: vec!["nob".into()],
        }
    }
}

/// Allocates stable, collision-free `{lemma}_{pos}_n` IDs across an entire
/// build run. Calling code should reuse one allocator for the whole
/// bundle so disambiguation suffixes (`_2`, `_3`) are deterministic.
#[derive(Debug, Default)]
pub struct IdAllocator {
    used: HashMap<String, u32>,
}

impl IdAllocator {
    pub fn new() -> Self {
        Self::default()
    }

    fn allocate(&mut self, lemma: &str, pos: &str) -> String {
        let base = format!("{}_{}", sanitize_id(lemma), pos.to_lowercase());
        let counter = self.used.entry(base.clone()).or_insert(0);
        *counter += 1;
        if *counter == 1 {
            base
        } else {
            format!("{}_{}", base, counter)
        }
    }
}

/// Render one source entry plus its enumerated surface forms into an
/// [`EntryInput`] ready for `dict_format::write_bundle`.
pub fn render_entry(
    source: &DictSourceEntry,
    surfaces: &[SurfaceForm],
    id_alloc: &mut IdAllocator,
    opts: &RenderOpts,
) -> EntryInput {
    let id = id_alloc.allocate(&source.lemma, &source.pos);
    let inner_html = render_body(source, opts);
    let search_keys = build_search_keys(source, surfaces);

    EntryInput {
        id,
        title: source.lemma.clone(),
        inner_html,
        search_keys,
    }
}

fn render_body(source: &DictSourceEntry, opts: &RenderOpts) -> String {
    let mut out = String::with_capacity(256);

    out.push_str("<h1>");
    escape_text_into(&source.lemma, &mut out);
    out.push_str("</h1>");

    out.push_str("<p class=\"pos\"><i>");
    escape_text_into(&source.pos, &mut out);
    out.push_str("</i></p>");

    let mgs: Vec<&MeaningGroup> = source
        .meaning_groups
        .iter()
        .filter(|mg| meaning_group_has_kept_lang(mg, &opts.keep_langs))
        .collect();

    if !mgs.is_empty() {
        out.push_str("<ol>");
        for mg in mgs {
            render_meaning_group(mg, opts, &mut out);
        }
        out.push_str("</ol>");
    }

    if let Some(src) = &source.src_attribution {
        out.push_str("<p class=\"src\"><small>");
        escape_text_into(src, &mut out);
        out.push_str("</small></p>");
    }

    out
}

fn meaning_group_has_kept_lang(mg: &MeaningGroup, keep: &[String]) -> bool {
    mg.translation_groups
        .iter()
        .any(|tg| keep.iter().any(|k| k == tg.lang.as_str()))
}

fn render_meaning_group(mg: &MeaningGroup, opts: &RenderOpts, out: &mut String) {
    let kept: Vec<&TranslationGroup> = mg
        .translation_groups
        .iter()
        .filter(|tg| opts.keep_langs.iter().any(|k| k == tg.lang.as_str()))
        .collect();
    if kept.is_empty() {
        return;
    }

    out.push_str("<li>");

    // Concatenate all kept TGs separated by "; ".
    for (i, tg) in kept.iter().enumerate() {
        if i > 0 {
            out.push_str("; ");
        }
        if let Some(re) = &tg.restriction {
            out.push_str("<i>");
            escape_text_into(re, out);
            out.push_str("</i> ");
        }
        for (j, t) in tg.targets.iter().enumerate() {
            if j > 0 {
                out.push_str(", ");
            }
            escape_text_into(&t.text, out);
        }
    }

    // Examples come after the translations.
    let mut any_examples = false;
    for tg in &kept {
        for ex in &tg.examples {
            if !any_examples {
                out.push_str("<div class=\"examples\">");
                any_examples = true;
            }
            out.push_str("<div class=\"example\"><i><b>");
            escape_text_into(&ex.source_lang, out);
            out.push_str("</b></i> — ");
            escape_text_into(&ex.translation, out);
            out.push_str("</div>");
        }
    }
    if any_examples {
        out.push_str("</div>");
    }

    out.push_str("</li>");
}

fn build_search_keys(source: &DictSourceEntry, surfaces: &[SurfaceForm]) -> Vec<EntrySearchKey> {
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut keys: Vec<EntrySearchKey> = Vec::new();

    // Lemma always indexed under itself.
    seen.insert(source.lemma.clone());
    keys.push(EntrySearchKey {
        keyword: source.lemma.clone(),
        headword: String::new(),
    });

    for sf in surfaces {
        if sf.surface.is_empty() {
            continue;
        }
        if !seen.insert(sf.surface.clone()) {
            continue;
        }
        // Skip the "lemma == surface" duplicate emitted by the FST for the
        // citation form when applicable.
        if sf.surface == source.lemma {
            continue;
        }
        let headword = if sf.analysis.is_empty() {
            sf.surface.clone()
        } else {
            format!("{} ({})", sf.surface, sf.analysis)
        };
        keys.push(EntrySearchKey {
            keyword: sf.surface.clone(),
            headword,
        });
    }

    keys
}

fn escape_text_into(s: &str, out: &mut String) {
    escape_text(s, out);
}

/// Strip characters that would invalidate an entry ID (whitespace, special
/// punctuation). Keeps Unicode letters as-is — Apple's IDX layer accepts
/// them.
fn sanitize_id(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_whitespace() {
            out.push('_');
        } else if c.is_alphanumeric() || c == '_' || c == '-' {
            out.push(c);
        } else {
            // Drop punctuation entirely; the remaining alpha-numeric IDs
            // stay readable in the bundle and unique within `IdAllocator`.
        }
    }
    if out.is_empty() {
        // Pathological case (lemma is all punctuation). Fall back to a
        // hash placeholder so we still get a valid ID.
        out.push_str("entry");
    }
    out
}

/// Default CSS — folds in `dict-sme-nob/deliv/macdict/MyDictionary.css`'s
/// rules so the rendered look matches the upstream DDK build.
pub fn default_css() -> &'static str {
    r#"@charset "UTF-8";
body { font-family: -apple-system, sans-serif; }
h1 { font-size: 1.4em; margin: 0 0 0.3em 0; }
h3 { font-size: 1.0em; margin: 0.6em 0 0.2em 0; }
p { margin: 0.4em 0; }
p.pos i { color: #666; font-size: 0.85em; }
p.src small { color: #888; }
ol { margin: 0.4em 0 0.4em 1.2em; padding: 0; }
li { margin: 0.2em 0; }
div.examples { margin: 0.3em 0 0 0.6em; }
div.example { margin: 0.15em 0; color: #333; }
div.example b { color: #003366; }
"#
}

// `escape_text` and `escape_attr` come from `dict_format::bundle`. Re-exported
// here for callers who construct EntryInput inner_html manually.
#[doc(hidden)]
pub use dict_format::bundle::escape_attr as _escape_attr;
