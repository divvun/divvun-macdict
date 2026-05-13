use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use dict_format::{AppleDictProperties, BundleMetadata, EntryInput, EntrySearchKey, write_bundle};

mod dcs;

fn main() -> ExitCode {
    let mut args = env::args().skip(1);
    let cmd = match args.next() {
        Some(c) => c,
        None => {
            print_usage();
            return ExitCode::from(2);
        }
    };

    match cmd.as_str() {
        "build" => {
            let Some(out_dir) = args.next() else {
                eprintln!("build: missing <out_dir>");
                return ExitCode::from(2);
            };
            match build_test_bundle(PathBuf::from(out_dir)) {
                Ok(p) => {
                    println!("wrote {}", p.display());
                    eprintln!("install with:");
                    eprintln!("  cp -R '{}' ~/Library/Dictionaries/", p.display());
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("build failed: {e}");
                    ExitCode::from(1)
                }
            }
        }
        "build-sme-nob" => {
            let mut positional: Vec<String> = Vec::new();
            let mut limit: Option<usize> = None;
            for arg in args.by_ref() {
                if let Some(v) = arg.strip_prefix("--limit=") {
                    limit = Some(v.parse().unwrap_or(0));
                } else {
                    positional.push(arg);
                }
            }
            if positional.len() < 3 {
                eprintln!(
                    "build-sme-nob: usage: build-sme-nob <source-dir> <generator.hfstol> <out-dir> [--limit=N]"
                );
                return ExitCode::from(2);
            }
            let source_dir = &positional[0];
            let generator = &positional[1];
            let out_dir = &positional[2];
            match build_sme_nob(
                Path::new(source_dir),
                Path::new(generator),
                Path::new(out_dir),
                limit,
            ) {
                Ok((p, stats)) => {
                    println!("wrote {}", p.display());
                    eprintln!(
                        "  {} entries / {} search keys / {} entries with no FST forms",
                        stats.entries_total, stats.total_search_keys, stats.entries_with_no_forms
                    );
                    eprintln!("install with:");
                    eprintln!("  cp -R '{}' ~/Library/Dictionaries/", p.display());
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("build-sme-nob failed: {e}");
                    ExitCode::from(1)
                }
            }
        }
        "enumerate" => {
            let Some(generator) = args.next() else {
                eprintln!("enumerate: missing <generator.hfstol> <lemma> [<lemma>…]");
                return ExitCode::from(2);
            };
            let lemmas: Vec<String> = args.collect();
            if lemmas.is_empty() {
                eprintln!("enumerate: missing at least one <lemma>");
                return ExitCode::from(2);
            }
            match probe_enumerate(Path::new(&generator), &lemmas) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("enumerate failed: {e}");
                    ExitCode::from(1)
                }
            }
        }
        "inspect" => {
            let bundle = args.next();
            let word = args.next();
            match (bundle, word) {
                (Some(b), Some(w)) => match inspect(Path::new(&b), &w) {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(e) => {
                        eprintln!("inspect failed: {e}");
                        ExitCode::from(1)
                    }
                },
                _ => {
                    eprintln!(
                        "inspect: missing args. usage: divvun-macdict inspect <bundle> <word>"
                    );
                    ExitCode::from(2)
                }
            }
        }
        "list" => match list_dictionaries() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("list failed: {e}");
                ExitCode::from(1)
            }
        },
        other => {
            eprintln!("unknown command: {other}");
            print_usage();
            ExitCode::from(2)
        }
    }
}

fn print_usage() {
    eprintln!("usage: divvun-macdict <command> [args]");
    eprintln!("commands:");
    eprintln!("  build <out_dir>");
    eprintln!("        build a tiny sample .dictionary bundle (one verb)");
    eprintln!("  build-sme-nob <source-dir> <generator.hfstol> <out-dir>");
    eprintln!("        full sme→nob pipeline: ingest dict-sme-nob source XML,");
    eprintln!("        enumerate inflected forms via the giellaLT generator FST,");
    eprintln!("        write a complete .dictionary bundle");
    eprintln!("  inspect <bundle> <word>       look up <word> through Apple's DCS* reader");
    eprintln!("  list                          enumerate dictionaries Apple's DCS* sees");
}

fn probe_enumerate(generator: &Path, lemmas: &[String]) -> dict_build::errors::Result<()> {
    let enumer = dict_build::enumerate::SurfaceEnumerator::load(generator)?;
    for lemma in lemmas {
        let t0 = std::time::Instant::now();
        let forms = enumer.enumerate(lemma);
        let dt = t0.elapsed();
        eprintln!("{:?}: {} forms in {:.1?}", lemma, forms.len(), dt);
        for (i, f) in forms.iter().take(8).enumerate() {
            eprintln!("  [{}] {} | {}", i, f.surface, f.analysis);
        }
        if forms.len() > 8 {
            eprintln!("  …({} more)", forms.len() - 8);
        }
    }
    Ok(())
}

fn build_sme_nob(
    source_dir: &Path,
    generator: &Path,
    out_dir: &Path,
    limit: Option<usize>,
) -> dict_build::errors::Result<(PathBuf, dict_build::BuildStats)> {
    if !source_dir.exists() {
        eprintln!("source dir not found: {}", source_dir.display());
    }
    if !generator.exists() {
        eprintln!("generator FST not found: {}", generator.display());
    }
    std::fs::create_dir_all(out_dir).ok();
    let bundle_path = out_dir.join("Nordsamisk-norsk ordbok.dictionary");
    let opts = dict_build::BuildOptions {
        limit_entries: limit,
        progress_every: Some(200),
    };
    let stats = dict_build::build_sme_nob_bundle_with(source_dir, generator, &bundle_path, &opts)?;
    Ok((bundle_path, stats))
}

fn build_test_bundle(out_dir: PathBuf) -> dict_format::Result<PathBuf> {
    let bundle_path = out_dir.join("DivvunTest.dictionary");
    let metadata = BundleMetadata {
        display_name: "Divvun Test".into(),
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

    let css = r#"@charset "UTF-8";
body { font-family: -apple-system, sans-serif; }
h1 { font-size: 1.4em; margin: 0 0 0.3em 0; }
p { margin: 0.4em 0; }
"#;

    write_bundle(&bundle_path, &metadata, &entries, css)?;
    Ok(bundle_path)
}

/// Open a bundle through Apple's `DCSDictionaryCreate` and run a lookup. This
/// is the "Apple's reader actually accepts our bytes" test — anything Apple's
/// implementation can parse, Dictionary.app can render.
fn inspect(bundle_path: &Path, word: &str) -> Result<(), String> {
    use dcs::*;

    if !bundle_path.exists() {
        return Err(format!("bundle does not exist: {}", bundle_path.display()));
    }

    let url = path_to_cfurl(bundle_path, true);
    if url.is_null() {
        return Err("CFURLCreateFromFileSystemRepresentation returned null".into());
    }

    let dict = unsafe { DCSDictionaryCreate(url) };
    unsafe { CFRelease(url) };
    if dict.is_null() {
        return Err(
            "DCSDictionaryCreate returned null — Apple's reader rejected the bundle".into(),
        );
    }

    let name = unsafe { DCSDictionaryGetName(dict) };
    let name_str = cfstring_to_string(name).unwrap_or_else(|| "<unnamed>".into());
    println!("opened: {} ({})", name_str, bundle_path.display());

    let search = rust_str_to_cfstring(word);
    if search.is_null() {
        unsafe { CFRelease(dict) };
        return Err("failed to allocate CFString for search term".into());
    }

    let records =
        unsafe { DCSCopyRecordsForSearchString(dict, search, std::ptr::null(), std::ptr::null()) };
    unsafe { CFRelease(search) };

    if records.is_null() {
        println!("no records returned for '{}'", word);
        unsafe { CFRelease(dict) };
        return Ok(());
    }

    let count = unsafe { CFArrayGetCount(records) };
    println!("{} record(s) for '{}'", count, word);

    for i in 0..count {
        let rec = unsafe { CFArrayGetValueAtIndex(records, i) };
        let headword = cfstring_to_string(unsafe { DCSRecordGetHeadword(rec) });
        let title = cfstring_to_string(unsafe { DCSRecordGetTitle(rec) });
        let body_cf = unsafe { DCSRecordCopyData(rec) };
        let body = cfstring_to_string(body_cf);
        if !body_cf.is_null() {
            unsafe { CFRelease(body_cf) };
        }

        println!("--- record {} ---", i);
        println!("  headword: {:?}", headword);
        println!("  title:    {:?}", title);
        if let Some(b) = body {
            let preview: String = b.chars().take(400).collect();
            println!("  body:     {}", preview);
            if b.chars().count() > 400 {
                println!(
                    "            …(truncated, total {} chars)",
                    b.chars().count()
                );
            }
        } else {
            println!("  body:     <none>");
        }
    }

    unsafe { CFRelease(records) };
    unsafe { CFRelease(dict) };
    Ok(())
}

/// Enumerate every dictionary Apple's DCS layer currently sees. Useful sanity
/// check that the system has registered our bundle.
fn list_dictionaries() -> Result<(), String> {
    use dcs::*;

    let array = unsafe { DCSCopyAvailableDictionaries() };
    if array.is_null() {
        return Err("DCSCopyAvailableDictionaries returned null".into());
    }
    let count = unsafe { CFArrayGetCount(array) };
    println!("{} dictionary/dictionaries registered", count);
    use std::io::Write;
    eprintln!("about to iterate");
    std::io::stderr().flush().ok();
    for i in 0..count.min(3) {
        eprintln!("[{i}] before GetValueAtIndex");
        std::io::stderr().flush().ok();
        let dict = unsafe { CFArrayGetValueAtIndex(array, i) };
        eprintln!("[{i}] got dict ptr {:p}", dict);
        std::io::stderr().flush().ok();
        let name = unsafe { DCSDictionaryGetName(dict) };
        eprintln!("[{i}] got name ptr {:p}", name);
        std::io::stderr().flush().ok();
        if name.is_null() {
            eprintln!("[{i}] <null name>");
            continue;
        }
        match cfstring_to_string(name) {
            Some(s) => eprintln!("[{i}] {s}"),
            None => eprintln!("[{i}] <unreadable>"),
        }
    }
    unsafe { CFRelease(array) };
    Ok(())
}
