//! Surface-form enumeration via the giellaLT generator FST.
//!
//! The shared [`SurfaceEnumerator`] holds the loaded FST + speller once
//! and is cheap to clone across threads (everything is `Arc` internally).
//! Each call to [`enumerate`](SurfaceEnumerator::enumerate) is independent,
//! so callers parallelise with rayon.

use std::path::Path;
use std::sync::Arc;

use divvun_fst::generator::{GenerationResult, GeneratorConfig};
use divvun_fst::speller::{HfstSpeller, Speller};
use divvun_fst::transducer::TransducerLoader;
use divvun_fst::transducer::hfst::HfstTransducer;
use divvun_fst::types::Weight;
use divvun_fst::vfs::Fs;

use crate::errors::{Error, Result};

/// One surface form for a lemma, with the analysis tags trailing it on the
/// FST input tape (e.g. `+V+Inf`, `+N+Pl+Loc+Foc/naj+Qst`).
#[derive(Debug, Clone)]
pub struct SurfaceForm {
    pub surface: String,
    pub analysis: String,
}

/// FST-backed enumerator. Cheap to clone (`Arc<HfstSpeller>` internally);
/// every clone shares the same memory-mapped FST. Per-lemma calls are
/// independent and safe to run from a thread pool.
#[derive(Clone)]
pub struct SurfaceEnumerator {
    speller: Arc<HfstSpeller<HfstTransducer, HfstTransducer>>,
    config: GeneratorConfig,
}

impl SurfaceEnumerator {
    /// Load an `*.hfstol` generator FST (input = lemma+tags, output = surface)
    /// from `generator_path`. The same file is used as both `lexicon` and
    /// `mutator` slots of `HfstSpeller` — the mutator side is unused by the
    /// `generate` walk, but `HfstSpeller::new` requires both.
    pub fn load(generator_path: &Path) -> Result<Self> {
        let lexicon = HfstTransducer::from_path(&Fs, generator_path)
            .map_err(|e| Error::Transducer(format!("lexicon: {e}")))?;
        let mutator = HfstTransducer::from_path(&Fs, generator_path)
            .map_err(|e| Error::Transducer(format!("mutator slot: {e}")))?;
        let speller = HfstSpeller::new(mutator, lexicon);
        Ok(Self {
            speller,
            config: default_config(),
        })
    }

    /// Override the walker config (depth/weight/iteration caps).
    pub fn with_config(mut self, config: GeneratorConfig) -> Self {
        self.config = config;
        self
    }

    /// Generate every reachable surface form whose input-tape prefix is `lemma`.
    /// Independent across calls — safe to invoke concurrently.
    pub fn enumerate(&self, lemma: &str) -> Vec<SurfaceForm> {
        let raw = self
            .speller
            .clone()
            .generate_with_config(lemma, &self.config);
        lift_results(raw)
    }
}

fn lift_results(raw: Vec<GenerationResult>) -> Vec<SurfaceForm> {
    raw.into_iter()
        .map(|r| SurfaceForm {
            surface: r.surface.to_string(),
            analysis: r.analysis.to_string(),
        })
        .collect()
}

/// Default config tuned for Sámi morphology against
/// `generator-gt-norm.hfstol`.
///
/// Empirically, naïve DFS through Sámi adjectives produces ~1200-2000
/// surface forms per lemma when uncapped — derivations, focus
/// particles, question-marker combinations, etc. multiply quickly. The
/// long tail of those forms is rarely useful for a dictionary lookup
/// (a user types `biillaheamethal`, not the lemma's 1500th derivation),
/// so we cap at 256 forms per lemma. That covers the core paradigm
/// (cases × number, comparative/superlative, basic derivations) and
/// keeps build time manageable.
fn default_config() -> GeneratorConfig {
    GeneratorConfig {
        max_depth: 32,
        max_weight: Weight(60.0),
        max_results: Some(256),
        max_iterations: Some(200_000),
    }
}
