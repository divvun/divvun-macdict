#![forbid(unsafe_code)]

//! End-to-end pipeline that turns a `dict-sme-nob` source tree plus a
//! giellaLT generator FST into a macOS `.dictionary` bundle.
//!
//! Usage:
//!
//! ```no_run
//! use std::path::Path;
//! use dict_build::build_sme_nob_bundle;
//!
//! build_sme_nob_bundle(
//!     Path::new("./dict-sme-nob"),
//!     Path::new("./generator-gt-norm.hfstol"),
//!     Path::new("/tmp/Nordsamisk-norsk ordbok.dictionary"),
//! ).unwrap();
//! ```

pub mod enumerate;
pub mod errors;
pub mod ingest;
pub mod render;

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use dict_format::{AppleDictProperties, BundleMetadata, EntryInput, write_bundle};
use rayon::prelude::*;

use crate::enumerate::{SurfaceEnumerator, SurfaceForm};
use crate::errors::Result;
use crate::ingest::ingest_source_dir;
use crate::render::{IdAllocator, RenderOpts, default_css, render_entry};

pub use crate::errors::Error;

/// Optional knobs for [`build_sme_nob_bundle`].
#[derive(Debug, Clone, Default)]
pub struct BuildOptions {
    /// Cap the number of source entries processed. `None` = all entries.
    /// Useful for smoke-testing the full pipeline without paying the
    /// full ~30k-entry cost.
    pub limit_entries: Option<usize>,
    /// Print progress to stderr every N processed entries.
    /// `None` or `Some(0)` disables progress output.
    pub progress_every: Option<usize>,
}

/// Top-level pipeline: read `dict-sme-nob/src/*.xml`, enumerate surface
/// forms via the generator FST at `generator_path`, render entries, and
/// write a complete `.dictionary` bundle to `bundle_path`.
pub fn build_sme_nob_bundle(
    source_dir: &Path,
    generator_path: &Path,
    bundle_path: &Path,
) -> Result<BuildStats> {
    build_sme_nob_bundle_with(
        source_dir,
        generator_path,
        bundle_path,
        &BuildOptions::default(),
    )
}

pub fn build_sme_nob_bundle_with(
    source_dir: &Path,
    generator_path: &Path,
    bundle_path: &Path,
    opts: &BuildOptions,
) -> Result<BuildStats> {
    let started = std::time::Instant::now();
    eprintln!("[1/4] ingesting source XML from {}", source_dir.display());
    let entries = ingest_source_dir(source_dir)?;
    let mut entries = entries;
    if let Some(limit) = opts.limit_entries {
        entries.truncate(limit);
    }
    eprintln!(
        "[1/4] {} entries ingested in {:.1?}",
        entries.len(),
        started.elapsed()
    );

    eprintln!("[2/4] loading generator FST {}", generator_path.display());
    let load_t0 = std::time::Instant::now();
    let enumer = SurfaceEnumerator::load(generator_path)?;
    eprintln!("[2/4] FST loaded in {:.1?}", load_t0.elapsed());

    eprintln!(
        "[3a/4] enumerating surface forms in parallel ({} threads)",
        rayon::current_num_threads()
    );
    let enum_t0 = std::time::Instant::now();
    let processed = AtomicUsize::new(0);
    let progress = opts.progress_every.filter(|n| *n > 0);
    let total = entries.len();
    let surfaces_per_entry: Vec<Vec<SurfaceForm>> = entries
        .par_iter()
        .map(|source| {
            let s = enumer.enumerate(&source.lemma);
            let n = processed.fetch_add(1, Ordering::Relaxed) + 1;
            if let Some(every) = progress {
                if n % every == 0 {
                    let rate = n as f64 / enum_t0.elapsed().as_secs_f64();
                    eprintln!("[3a/4]   {}/{} lemmas enumerated ({:.0}/s)", n, total, rate);
                }
            }
            s
        })
        .collect();
    eprintln!("[3a/4] enumeration done in {:.1?}", enum_t0.elapsed());

    eprintln!("[3b/4] rendering {} entries", entries.len());
    let render_t0 = std::time::Instant::now();
    let mut id_alloc = IdAllocator::new();
    let render_opts = RenderOpts::default();
    let mut rendered: Vec<EntryInput> = Vec::with_capacity(entries.len());
    let mut total_keys: usize = 0;
    let mut entries_with_no_forms: usize = 0;
    for (source, surfaces) in entries.iter().zip(surfaces_per_entry.iter()) {
        if surfaces.is_empty() {
            entries_with_no_forms += 1;
        }
        let entry = render_entry(source, surfaces, &mut id_alloc, &render_opts);
        total_keys += entry.search_keys.len();
        rendered.push(entry);
    }
    eprintln!(
        "[3b/4] render done in {:.1?} — {} keys total",
        render_t0.elapsed(),
        total_keys
    );

    let metadata = BundleMetadata {
        display_name: "Nordsamisk-norsk ordbok".into(),
        bundle_identifier: "no.divvun.dictionary.sme-nob".into(),
        copyright: Some("(c) Nils Jernsletten, Giellatekno, and Divvun at UiT. CC-BY-4.0.".into()),
        manufacturer: Some("Divvun".into()),
        source_lang: "se".into(),
        target_lang: "nb".into(),
        apple_dict: AppleDictProperties::minimal(),
    };

    eprintln!("[4/4] writing bundle to {}", bundle_path.display());
    let write_t0 = std::time::Instant::now();
    write_bundle(bundle_path, &metadata, &rendered, default_css())?;
    eprintln!("[4/4] bundle written in {:.1?}", write_t0.elapsed());

    Ok(BuildStats {
        entries_total: entries.len(),
        entries_with_no_forms,
        total_search_keys: total_keys,
    })
}

#[derive(Debug, Clone, Copy)]
pub struct BuildStats {
    pub entries_total: usize,
    pub entries_with_no_forms: usize,
    pub total_search_keys: usize,
}
