//! `dict-re` — Apple Dictionary Development Kit driver, used as a reverse-engineering
//! oracle for the `.dictionary` binary formats we don't yet understand
//! (`KeyText.index`, `EntryID.{index,data}`).
//!
//! Given a list of keys, this tool synthesises a minimal DDK input
//! (`Source.xml` + `MyInfo.plist` + `MyDictionary.css`), runs Apple's
//! `build_dict.sh`, and copies the resulting binary files into a labelled
//! output directory. We hexdump those, diff variants, and derive the
//! on-disk trie format empirically.
//!
//! **Developer-only**: never shipped to end users. The end product is a
//! pure-Rust binary that emits these formats directly.

use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const DDK_DIR_DEFAULT: &str = "~/Dictionary Development Kit";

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
        "case" => {
            // Run a named case: keys come after.
            let name = match args.next() {
                Some(n) => n,
                None => {
                    eprintln!("case: missing <name>");
                    return ExitCode::from(2);
                }
            };
            let keys: Vec<String> = args.collect();
            if keys.is_empty() {
                eprintln!("case: missing keys");
                return ExitCode::from(2);
            }
            run_case(&name, &keys.iter().map(|s| s.as_str()).collect::<Vec<_>>())
        }
        "suite" => run_suite(),
        other => {
            eprintln!("unknown command: {other}");
            print_usage();
            ExitCode::from(2)
        }
    }
}

fn print_usage() {
    eprintln!("usage: dict-re <command> [args]");
    eprintln!("commands:");
    eprintln!("  case <name> <key1> [key2 ...]   build a single test case");
    eprintln!(
        "  suite                            build the standard RE suite (a, ab, a+b, abc+abd, ...)"
    );
    eprintln!();
    eprintln!(
        "Output goes under fixtures/<name>/{{Body.data, KeyText.{{index,data}}, EntryID.*, ...}}."
    );
}

fn run_case(name: &str, keys: &[&str]) -> ExitCode {
    match build_one(name, keys) {
        Ok(out) => {
            println!("✓ {name}: built at {}", out.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("✗ {name}: {e}");
            ExitCode::from(1)
        }
    }
}

fn run_suite() -> ExitCode {
    let cases: &[(&str, &[&str])] = &[
        ("01_one_key_a", &["a"]),
        ("02_one_key_aa", &["aa"]),
        ("03_two_disjoint_a_b", &["a", "b"]),
        ("04_two_shared_prefix_abc_abd", &["abc", "abd"]),
        ("05_two_prefix_chain_ab_abc", &["ab", "abc"]),
        ("06_chain_a_ab_abc_abcd", &["a", "ab", "abc", "abcd"]),
        (
            "07_branching_26",
            &[
                "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p",
                "q", "r", "s", "t", "u", "v", "w", "x", "y", "z",
            ],
        ),
        ("08_non_ascii_ø_đ", &["ø", "đ"]),
        ("09_sami_pair", &["dieđihit", "dieđiheami"]),
        ("10_repeated_pair", &["cat", "cats"]),
    ];

    let mut all_ok = true;
    for (name, keys) in cases {
        match build_one(name, keys) {
            Ok(out) => println!("✓ {name}: {}", out.display()),
            Err(e) => {
                eprintln!("✗ {name}: {e}");
                all_ok = false;
            }
        }
    }
    if all_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn build_one(name: &str, keys: &[&str]) -> Result<PathBuf, String> {
    let ddk =
        ddk_dir().ok_or("DDK not found — set DDK_DIR or place at ~/Dictionary Development Kit/")?;

    // Per-case temp build dir, then copy the binary outputs to the fixtures dir.
    let work = std::env::temp_dir().join(format!("dict-re-{}-{}", name, std::process::id()));
    if work.exists() {
        fs::remove_dir_all(&work).map_err(|e| format!("clean work dir: {e}"))?;
    }
    fs::create_dir_all(&work).map_err(|e| format!("create work dir: {e}"))?;

    write_source_xml(&work.join("Source.xml"), keys).map_err(|e| format!("write xml: {e}"))?;
    write_info_plist(&work.join("MyInfo.plist"), name).map_err(|e| format!("write plist: {e}"))?;
    write_minimal_css(&work.join("Style.css")).map_err(|e| format!("write css: {e}"))?;

    let build_dict_sh = ddk.join("bin").join("build_dict.sh");
    if !build_dict_sh.exists() {
        return Err(format!("missing {}", build_dict_sh.display()));
    }

    // -s 0 disables `add_supplementary_key` (case-fold variants etc.) so the trie
    // contains only what we asked for. Critical for clean RE comparisons.
    let output = Command::new(&build_dict_sh)
        .arg("-s")
        .arg("0")
        .arg(name)
        .arg("Source.xml")
        .arg("Style.css")
        .arg("MyInfo.plist")
        .current_dir(&work)
        .env("DICT_BUILD_TOOL_DIR", &ddk)
        .output()
        .map_err(|e| format!("spawn build_dict.sh: {e}"))?;

    // The script's final `cp -XRf` for OtherResources fails on this system because
    // `-X` isn't supported by GNU cp. The bundle is already built by then, so we
    // proceed even if the script returned non-zero — but report the stderr.
    let stderr = String::from_utf8_lossy(&output.stderr);
    let bundle_dir = work.join("objects").join(format!("{name}.dictionary"));
    let alt_bundle_dir = work.join("objects").join("dict.dictionary");
    let actual_bundle = if bundle_dir.exists() {
        bundle_dir
    } else if alt_bundle_dir.exists() {
        alt_bundle_dir
    } else {
        return Err(format!(
            "build_dict.sh produced no bundle. exit={:?} stderr=\n{}",
            output.status, stderr
        ));
    };

    // Copy the binary outputs into fixtures/<name>/ in the repo for inspection.
    let repo_root = repo_root().ok_or("can't locate repo root (CARGO_MANIFEST_DIR)")?;
    let fixture_dir = repo_root.join("fixtures").join(name);
    if fixture_dir.exists() {
        fs::remove_dir_all(&fixture_dir).map_err(|e| format!("clean fixture dir: {e}"))?;
    }
    fs::create_dir_all(&fixture_dir).map_err(|e| format!("create fixture dir: {e}"))?;

    // Older 10.5 layout has binaries directly under Contents/; newer 10.11 under Contents/Resources/.
    let candidates = [
        actual_bundle.join("Contents"),
        actual_bundle.join("Contents").join("Resources"),
    ];
    let bin_files = [
        "Body.data",
        "KeyText.index",
        "KeyText.data",
        "EntryID.index",
        "EntryID.data",
    ];
    for f in bin_files {
        let mut copied = false;
        for c in &candidates {
            let src = c.join(f);
            if src.exists() {
                let dst = fixture_dir.join(f);
                fs::copy(&src, &dst).map_err(|e| format!("copy {f}: {e}"))?;
                copied = true;
                break;
            }
        }
        if !copied {
            // Some files may legitimately be absent (e.g. EntryID for trivial bundles).
            eprintln!("  (no {f} produced)");
        }
    }
    // Also copy the generated Info.plist (may differ from our input — script extends it).
    for c in &candidates {
        let src = actual_bundle.join("Contents").join("Info.plist");
        if src.exists() {
            let _ = fs::copy(&src, fixture_dir.join("Info.plist"));
            break;
        }
        let _ = c; // silence warning
    }

    // ALSO save the pre-readonly customized_template.plist if we can find it.
    // build_dict.sh removes it, but `mv` semantics preserve the file content
    // somewhere accessible. Easiest: re-run generate_dict_template.sh ourselves.
    let dict_prop_list = work.join("objects").join("dict_prop_list.txt");
    let _ = dict_prop_list; // generate_dict_template runs and removes intermediate files
    // The reliable capture: run build_dict.sh with a hook script that saves the
    // template before make_readonly runs. For now, generate it manually:
    let plist_path = work.join("MyInfo.plist");
    if plist_path.exists() {
        let template_out = fixture_dir.join("customized_template.plist");
        let extract_xsl = ddk.join("bin").join("extract_property.xsl");
        let generate_template = ddk.join("bin").join("generate_dict_template.sh");
        if extract_xsl.exists() && generate_template.exists() {
            // First convert MyInfo.plist to text format
            let _ = Command::new("plutil")
                .args(["-s", "MyInfo.plist"])
                .current_dir(&work)
                .status();
            let prop_list_path = work.join("dict_prop_list.txt");
            let xsl_status = Command::new("xsltproc")
                .arg(&extract_xsl)
                .arg("MyInfo.plist")
                .stdout(fs::File::create(&prop_list_path).map_err(|e| format!("prop_list: {e}"))?)
                .current_dir(&work)
                .status()
                .map_err(|e| format!("xsltproc: {e}"))?;
            if xsl_status.success() {
                // Then generate_dict_template
                let template = Command::new(&generate_template)
                    .args(["-c", "1", "-t", "0"])
                    .arg("dict_prop_list.txt")
                    .current_dir(&work)
                    .env("DICT_BUILD_TOOL_DIR", &ddk)
                    .output();
                if let Ok(out) = template {
                    if out.status.success() {
                        let _ = fs::write(&template_out, &out.stdout);
                    }
                }
            }
        }
    }

    // Save the input keys for traceability.
    let mut keys_txt = fs::File::create(fixture_dir.join("input_keys.txt"))
        .map_err(|e| format!("input keys: {e}"))?;
    for k in keys {
        writeln!(keys_txt, "{k}").map_err(|e| format!("input keys: {e}"))?;
    }

    Ok(fixture_dir)
}

fn ddk_dir() -> Option<PathBuf> {
    if let Ok(env) = std::env::var("DDK_DIR") {
        let p = PathBuf::from(env);
        if p.exists() {
            return Some(p);
        }
    }
    let home = std::env::var("HOME").ok()?;
    let p = PathBuf::from(home).join("Dictionary Development Kit");
    if p.exists() {
        return Some(p);
    }
    eprintln!("(default DDK path: {DDK_DIR_DEFAULT})");
    None
}

fn repo_root() -> Option<PathBuf> {
    // CARGO_MANIFEST_DIR is the dict-re crate dir; go up two levels for the repo root.
    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    crate_dir.parent()?.parent().map(|p| p.to_path_buf())
}

fn write_source_xml(path: &Path, keys: &[&str]) -> std::io::Result<()> {
    let mut s = String::new();
    s.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    s.push_str(
        "<d:dictionary xmlns=\"http://www.w3.org/1999/xhtml\" \
                 xmlns:d=\"http://www.apple.com/DTDs/DictionaryService-1.0.rng\">\n",
    );
    for (i, k) in keys.iter().enumerate() {
        let id = format!("e_{i}");
        let title = xml_escape(k);
        s.push_str(&format!("<d:entry id=\"{id}\" d:title=\"{title}\">\n"));
        s.push_str(&format!("\t<d:index d:value=\"{title}\"/>\n"));
        s.push_str(&format!("\t<h1>{title}</h1>\n"));
        s.push_str(&format!("\t<p>entry for {title}</p>\n"));
        s.push_str("</d:entry>\n");
    }
    s.push_str("</d:dictionary>\n");
    fs::write(path, s)
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

fn write_info_plist(path: &Path, name: &str) -> std::io::Result<()> {
    let s = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n\
         \t<key>CFBundleDevelopmentRegion</key><string>en</string>\n\
         \t<key>CFBundleIdentifier</key><string>no.divvun.dict-re.{name}</string>\n\
         \t<key>CFBundleName</key><string>{name}</string>\n\
         \t<key>CFBundleShortVersionString</key><string>0.1</string>\n\
         \t<key>DCSDictionaryCopyright</key><string>(c) dev</string>\n\
         \t<key>DCSDictionaryManufacturerName</key><string>Divvun</string>\n\
         </dict>\n</plist>\n",
    );
    fs::write(path, s)
}

fn write_minimal_css(path: &Path) -> std::io::Result<()> {
    fs::write(path, "/* dict-re */\nbody { font-family: sans-serif; }\n")
}
