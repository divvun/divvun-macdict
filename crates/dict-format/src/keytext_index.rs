//! `KeyText.index` writer — calls Apple's `IDX*` trie-building APIs in
//! `CoreServices.framework`.
//!
//! These three exported (but undocumented) symbols are what
//! `~/Dictionary Development Kit/bin/build_key_index` uses internally:
//!
//! - `IDXCreateIndexObject(allocator, properties_dict, bundle_url) -> handle`
//! - `IDXBuildIndexWithRecords(handle, records_array, helper, NULL) -> Boolean`
//! - `IDXCreateFlattenData(handle) -> NSData`
//!
//! By calling them ourselves we get bit-identical trie output to what the DDK
//! produces, without needing to RE the on-disk trie format. CoreServices is
//! a system framework on every macOS, so this introduces no new runtime dep.
//!
//! Status: experimental. Signatures derived from disassembling
//! `build_key_index`. The exact shape of `properties_dict` and the records
//! array still needs to be confirmed empirically — first against
//! `fixtures/01_one_key_a/KeyText.index`.

#![allow(unsafe_code)]

use std::ffi::c_void;
use std::path::Path;

use std::panic::AssertUnwindSafe;

use objc2::exception::catch;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::{NSData, NSDictionary, NSMutableArray, NSNumber, NSString, NSURL};

/// Opaque handle returned by `IDXCreateIndexObject`. We never deref it from
/// Rust — only pass it back to other `IDX*` functions.
type IDXIndexRef = *mut c_void;

unsafe extern "C" {
    /// `make_dict_package` calls this. Sets up bundle state IDX needs.
    /// arg1 = NSURL of bundle dir, arg2 = NSDictionary loaded from
    /// customized_template.plist (full IDX schema, not its URL).
    pub fn IDXCreateDictionaryPackage(
        bundle_url: *const AnyObject,
        template_dict: *const AnyObject,
    ) -> bool;

    /// arg1 = NSURL of bundle dir, arg2 = NSString name like "KeyText.index" / "Body.data".
    fn IDXCreateIndexObject(
        allocator: *const c_void,
        bundle_url: *const AnyObject,
        index_name: *const AnyObject,
    ) -> IDXIndexRef;

    /// Per-record add. Two call shapes seen across DDK binaries:
    ///
    /// - `add_key_index_record`: `(handle, NSString key, NSData flat, NULL)` — index by key.
    /// - `add_body_record`: `(handle, NULL, NSData body_bytes, *mut i32 out_body_id)` — body returns id.
    ///
    /// We declare arg4 as `*mut c_void` so callers pick whichever role.
    fn IDXAddRecord(
        index: IDXIndexRef,
        key_text_or_null: *const AnyObject,
        flat_data: *const AnyObject,
        out_body_id_or_null: *mut c_void,
    ) -> bool;

    /// Serialize a record (or the whole index) to bytes. **2-arg**:
    /// `(handle, record_dict)` for per-record path.
    fn IDXCreateFlattenData(index: IDXIndexRef, payload: *const AnyObject) -> *const AnyObject;

    /// Bulk add — what `build_key_index` uses for KeyText.index.
    ///
    /// Signature derived from disassembling
    /// `~/Dictionary Development Kit/bin/build_key_index`:
    ///
    /// ```text
    ///   x0 = handle (from IDXCreateIndexObject)
    ///   x1 = NSMutableArray of NSString lookup keys (one per record)
    ///   x2 = NSMutableArray of NSData (each element from IDXCreateFlattenData(handle, dict_for_record))
    ///   x3 = NULL
    /// ```
    ///
    /// Earlier RE attempts in this project tried passing a single
    /// records-of-dicts array; that's wrong, the call actually takes
    /// **two parallel arrays**. Massively faster than `IDXAddRecord`-per-key
    /// because Apple's code can build the trie in one pass.
    fn IDXBuildIndexWithRecords(
        index: IDXIndexRef,
        keys_array: *const AnyObject,
        records_array: *const AnyObject,
        reserved: *const c_void,
    ) -> bool;
}

/// One record passed to `IDXBuildIndexWithRecords`. Field meanings mirror
/// the TSV record format documented by `build_key_index --help`:
/// `key_text<tab>body_id<tab>flags<tab>title<tab>anchor<tab>yomi<tab>entry_title`.
#[derive(Debug, Clone, Default)]
pub struct IndexRecord {
    pub key_text: String,
    pub body_id: i64,
    pub flags: i64,
    pub title: String,
    pub anchor: String,
    pub yomi: String,
    pub entry_title: String,
}

/// Initialize a `.dictionary` bundle directory at `bundle_path` from a
/// customized template plist (see DDK `generate_dict_template.sh`). Wraps
/// `IDXCreateDictionaryPackage` — must be called before any
/// `IDXCreateIndexObject` against the same bundle.
pub fn create_dictionary_package(
    bundle_path: &Path,
    template_plist_path: &Path,
) -> Result<(), String> {
    let bundle_url = url_from_path(bundle_path);
    let template_url = {
        let s = NSString::from_str(&template_plist_path.to_string_lossy());
        NSURL::fileURLWithPath_isDirectory(&s, false)
    };
    let template_dict: Retained<NSDictionary<NSString, AnyObject>> = unsafe {
        objc2::msg_send![
            objc2::class!(NSDictionary),
            dictionaryWithContentsOfURL: &*template_url,
        ]
    };

    let ok = catch(AssertUnwindSafe(|| unsafe {
        IDXCreateDictionaryPackage(
            Retained::as_ptr(&bundle_url) as *const AnyObject,
            Retained::as_ptr(&template_dict) as *const AnyObject,
        )
    }))
    .map_err(|exc| match exc {
        Some(e) => format!("IDXCreateDictionaryPackage threw: {:?}", e),
        None => "IDXCreateDictionaryPackage threw an unknown exception".into(),
    })?;
    if !ok {
        return Err("IDXCreateDictionaryPackage returned false".into());
    }
    Ok(())
}

/// Build an index file (`KeyText.index` or `EntryID.index`) via the per-record
/// `IDXAddRecord` path that `add_key_index_record` uses. Caller is responsible
/// for having already called `create_dictionary_package` on the bundle.
///
/// Per-record sequence (per `add_key_index_record` disassembly):
/// 1. Build NSDictionary with DCS* keys.
/// 2. `flat = IDXCreateFlattenData(handle, dict)` → NSData.
/// 3. `IDXAddRecord(handle, dict, flat, NULL)`.
///
/// After all records added, finalize by ... (TBD — likely another flatten/close).
pub fn build_index(
    bundle_path: &Path,
    index_name: &str,
    records: &[IndexRecord],
) -> Result<(), String> {
    let bundle_url = url_from_path(bundle_path);
    let index_name_ns = NSString::from_str(index_name);

    let handle = catch(AssertUnwindSafe(|| unsafe {
        IDXCreateIndexObject(
            std::ptr::null(),
            Retained::as_ptr(&bundle_url) as *const AnyObject,
            Retained::as_ptr(&index_name_ns) as *const AnyObject,
        )
    }))
    .map_err(|exc| match exc {
        Some(e) => format!("IDXCreateIndexObject threw: {:?}", e),
        None => "IDXCreateIndexObject threw an unknown exception".into(),
    })?;
    if handle.is_null() {
        return Err("IDXCreateIndexObject returned null".into());
    }

    // Bulk path: build two parallel NSMutableArrays of (lookup-key NSString,
    // flattened-record NSData) and pass them to IDXBuildIndexWithRecords —
    // the same call shape `build_key_index` uses internally. Each record
    // still requires one IDXCreateFlattenData call to serialize its dict,
    // but we skip the per-record IDXAddRecord (and the trie-mutation cost
    // it carries) by letting Apple's code do it in one bulk insert.
    let dcs_keys = DcsKeys::new();

    let result: Result<(), String> = catch(AssertUnwindSafe(|| -> Result<(), String> {
        let keys_array: Retained<NSMutableArray<NSString>> = NSMutableArray::new();
        let datas_array: Retained<NSMutableArray<NSData>> = NSMutableArray::new();

        for r in records {
            let dict = record_to_dict_with_keys(r, &dcs_keys);
            let dict_ptr = Retained::as_ptr(&dict) as *const AnyObject;

            let flat_ptr = unsafe { IDXCreateFlattenData(handle, dict_ptr) };
            if flat_ptr.is_null() {
                return Err(format!(
                    "IDXCreateFlattenData(record {:?}) returned null",
                    r.key_text
                ));
            }
            // SAFETY: the IDX function returns +1 retained NSData. We claim
            // ownership via `from_raw`, which adopts without re-retaining,
            // matching the create-rule (CF/Foundation: function names with
            // "Create" or "Copy" return +1 ownership).
            let flat: Retained<NSData> = unsafe {
                Retained::from_raw(flat_ptr as *mut NSData)
                    .expect("IDXCreateFlattenData returned non-null but Retained::from_raw failed")
            };

            let key_ns = NSString::from_str(&r.key_text);

            keys_array.addObject(&key_ns);
            datas_array.addObject(&flat);
        }

        let ok = unsafe {
            IDXBuildIndexWithRecords(
                handle,
                Retained::as_ptr(&keys_array) as *const AnyObject,
                Retained::as_ptr(&datas_array) as *const AnyObject,
                std::ptr::null(),
            )
        };
        if !ok {
            return Err("IDXBuildIndexWithRecords returned false".into());
        }
        Ok(())
    }))
    .map_err(|exc| match exc {
        Some(e) => format!("IDX bulk path threw: {:?}", e),
        None => "IDX bulk path threw an unknown exception".into(),
    })?;
    result?;

    Ok(())
}

fn url_from_path(path: &Path) -> Retained<NSURL> {
    let path_str = path.to_string_lossy();
    let s = NSString::from_str(&path_str);
    NSURL::fileURLWithPath_isDirectory(&s, true)
}

/// The 7 fixed `DCS*` NSString keys an IDX KeyText record carries. Build
/// once per `build_index` call and reuse for every record — saves
/// 7 × N NSString allocations on bundles with N records.
struct DcsKeys {
    keyword: Retained<NSString>,
    external_body_id: Retained<NSString>,
    private_flag: Retained<NSString>,
    headword: Retained<NSString>,
    anchor: Retained<NSString>,
    yomi_word: Retained<NSString>,
    entry_title: Retained<NSString>,
}

impl DcsKeys {
    fn new() -> Self {
        Self {
            keyword: NSString::from_str("DCSKeyword"),
            external_body_id: NSString::from_str("DCSExternalBodyID"),
            private_flag: NSString::from_str("DCSPrivateFlag"),
            headword: NSString::from_str("DCSHeadword"),
            anchor: NSString::from_str("DCSAnchor"),
            yomi_word: NSString::from_str("DCSYomiWord"),
            entry_title: NSString::from_str("DCSEntryTitle"),
        }
    }
}

fn record_to_dict_with_keys(
    r: &IndexRecord,
    dcs: &DcsKeys,
) -> Retained<NSDictionary<NSString, AnyObject>> {
    let key_text = NSString::from_str(&r.key_text);
    let title = NSString::from_str(&r.title);
    let anchor = NSString::from_str(&r.anchor);
    let yomi = NSString::from_str(&r.yomi);
    let entry_title = NSString::from_str(&r.entry_title);
    let body_id = NSNumber::new_i64(r.body_id);
    let flags = NSNumber::new_i64(r.flags);

    let keys: [&NSString; 7] = [
        &dcs.keyword,
        &dcs.external_body_id,
        &dcs.private_flag,
        &dcs.headword,
        &dcs.anchor,
        &dcs.yomi_word,
        &dcs.entry_title,
    ];
    let values: [&AnyObject; 7] = [
        any_obj(&key_text),
        any_obj(&body_id),
        any_obj(&flags),
        any_obj(&title),
        any_obj(&anchor),
        any_obj(&yomi),
        any_obj(&entry_title),
    ];
    NSDictionary::<NSString, AnyObject>::from_slices(&keys, &values)
}

/// Cast any objc2 type to `&AnyObject` for heterogeneous NSDictionary values.
fn any_obj<T>(obj: &T) -> &AnyObject
where
    T: AsRef<AnyObject>,
{
    obj.as_ref()
}

/// One Body.data entry: arbitrary bytes (typically `<d:entry…</d:entry>\n` HTML).
#[derive(Debug, Clone)]
pub struct BodyEntry {
    pub bytes: Vec<u8>,
}

/// Add Body.data entries via the per-record `IDXAddRecord` path that
/// `add_body_record` uses. Returns one assigned body_id per input entry, in
/// order — these IDs are what KeyText records' `body_id` field should reference.
pub fn build_body(bundle_path: &Path, entries: &[BodyEntry]) -> Result<Vec<i32>, String> {
    let bundle_url = url_from_path(bundle_path);
    let index_name = NSString::from_str("Body.data");

    let handle = catch(AssertUnwindSafe(|| unsafe {
        IDXCreateIndexObject(
            std::ptr::null(),
            Retained::as_ptr(&bundle_url) as *const AnyObject,
            Retained::as_ptr(&index_name) as *const AnyObject,
        )
    }))
    .map_err(|exc| match exc {
        Some(e) => format!("IDXCreateIndexObject(Body.data) threw: {:?}", e),
        None => "IDXCreateIndexObject(Body.data) threw unknown".into(),
    })?;
    if handle.is_null() {
        return Err("IDXCreateIndexObject(Body.data) returned null".into());
    }

    // `add_body_record` does NOT call IDXCreateFlattenData — confirmed via
    // `nm -u`: it imports only `_IDXAddRecord` and `_IDXCreateIndexObject`.
    // It passes the raw entry NSData directly. Going through FlattenData (as
    // the KeyText path does) prepends a 4-byte length prefix, which produces
    // a Body.data Dictionary.app accepts structurally but renders as empty.
    let mut body_ids = Vec::with_capacity(entries.len());
    for entry in entries {
        let data = objc2_foundation::NSData::with_bytes(&entry.bytes);
        let data_ptr = Retained::as_ptr(&data) as *const AnyObject;

        let mut out_body_id: i32 = 0;
        let added = catch(AssertUnwindSafe(|| unsafe {
            IDXAddRecord(
                handle,
                std::ptr::null(),
                data_ptr,
                &mut out_body_id as *mut i32 as *mut c_void,
            )
        }))
        .map_err(|exc| match exc {
            Some(e) => format!("IDXAddRecord(body) threw: {:?}", e),
            None => "IDXAddRecord(body) threw unknown".into(),
        })?;
        if !added {
            return Err("IDXAddRecord(body) returned false".into());
        }
        body_ids.push(out_body_id);
    }

    Ok(body_ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Full pipeline: IDXCreateDictionaryPackage → IDXCreateIndexObject →
    /// IDXBuildIndexWithRecords → IDXCreateFlattenData.
    #[test]
    #[ignore = "uses CoreServices; run on demand"]
    fn idx_one_key_smoke() {
        let fixture_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("fixtures")
            .join("01_one_key_a");
        let template_path = fixture_root.join("customized_template.plist");
        assert!(
            template_path.exists(),
            "fixture customized_template.plist missing"
        );

        let bundle =
            std::env::temp_dir().join(format!("idx-smoke-{}.dictionary", std::process::id()));
        let _ = std::fs::remove_dir_all(&bundle);

        let bundle_url = url_from_path(&bundle);
        let template_url = {
            let s = NSString::from_str(&template_path.to_string_lossy());
            NSURL::fileURLWithPath_isDirectory(&s, false)
        };

        // Load the customized_template.plist as an NSDictionary (matches
        // make_dict_package's `+[NSDictionary dictionaryWithContentsOfURL:]`).
        let template_dict: Retained<NSDictionary<NSString, AnyObject>> = unsafe {
            objc2::msg_send![
                objc2::class!(NSDictionary),
                dictionaryWithContentsOfURL: &*template_url,
            ]
        };
        eprintln!("template_dict count: {}", template_dict.count());

        // Step 1: IDXCreateDictionaryPackage to seed the bundle.
        let pkg_ok = catch(AssertUnwindSafe(|| unsafe {
            IDXCreateDictionaryPackage(
                Retained::as_ptr(&bundle_url) as *const AnyObject,
                Retained::as_ptr(&template_dict) as *const AnyObject,
            )
        }))
        .map_err(|e| match e {
            Some(ex) => format!("threw: {:?}", ex),
            None => "threw unknown".into(),
        });
        match pkg_ok {
            Ok(true) => eprintln!("CreateDictionaryPackage ok at {}", bundle.display()),
            Ok(false) => panic!("IDXCreateDictionaryPackage returned false"),
            Err(e) => panic!("IDXCreateDictionaryPackage {e}"),
        }

        // Verify bundle was created.
        assert!(bundle.exists(), "package didn't create bundle dir");
        let info_plist = bundle.join("Contents/Info.plist");
        assert!(info_plist.exists(), "bundle missing Info.plist");

        // Step 2: IDXCreateIndexObject for KeyText.index.
        let index_name = NSString::from_str("KeyText.index");
        let handle = catch(AssertUnwindSafe(|| unsafe {
            IDXCreateIndexObject(
                std::ptr::null(),
                Retained::as_ptr(&bundle_url) as *const AnyObject,
                Retained::as_ptr(&index_name) as *const AnyObject,
            )
        }))
        .map_err(|e| match e {
            Some(ex) => format!("threw: {:?}", ex),
            None => "threw unknown".into(),
        });
        let handle = match handle {
            Ok(h) if !h.is_null() => {
                eprintln!("CreateIndexObject ok: {:p}", h);
                h
            }
            Ok(_) => panic!("IDXCreateIndexObject returned null"),
            Err(e) => panic!("IDXCreateIndexObject {e}"),
        };

        // Steps 3-4: per-record IDXCreateFlattenData + IDXAddRecord, all via
        // build_index. A successful run should write KeyText.index into the
        // bundle (IDXAddRecord persists internally).
        let records = vec![IndexRecord {
            key_text: "a".into(),
            body_id: 1,
            flags: 0,
            title: "a".into(),
            anchor: String::new(),
            yomi: String::new(),
            entry_title: "a".into(),
        }];
        let _ = handle; // build_index opens its own handle on the same bundle

        match build_index(&bundle, "KeyText.index", &records) {
            Ok(()) => eprintln!("build_index ok"),
            Err(e) => panic!("build_index failed: {e}"),
        }

        // After IDXAddRecord, did Apple write the index file to disk?
        let our_idx = bundle.join("Contents").join("KeyText.index");
        if our_idx.exists() {
            let bytes = std::fs::read(&our_idx).unwrap();
            eprintln!("our KeyText.index: {} bytes", bytes.len());

            let fixture_idx = fixture_root.join("KeyText.index");
            let expected = std::fs::read(&fixture_idx).unwrap();
            eprintln!("DDK fixture KeyText.index: {} bytes", expected.len());

            if bytes == expected {
                eprintln!("✓ byte-identical to DDK output");
            } else {
                let first_diff = bytes.iter().zip(expected.iter()).position(|(a, b)| a != b);
                eprintln!(
                    "✗ differs (first diff at byte {:?}, lengths ours={} expected={})",
                    first_diff,
                    bytes.len(),
                    expected.len()
                );
            }
        } else {
            eprintln!(
                "(no KeyText.index landed at {} — Apple may need an explicit close/finalize)",
                our_idx.display()
            );
        }
    }

    /// Full end-to-end IDX pipeline: create_dictionary_package → build_body
    /// → build_index for KeyText. Output bundle has Info.plist, Body.data,
    /// KeyText.{index,data} all written by Apple's IDX. Should be a complete,
    /// searchable .dictionary.
    ///
    /// Output bundle path is printed; install to ~/Library/Dictionaries/ and test.
    #[test]
    #[ignore = "uses CoreServices; run on demand"]
    fn idx_full_bundle_smoke() {
        let fixture_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("fixtures")
            .join("01_one_key_a");

        let bundle =
            std::env::temp_dir().join(format!("idx-full-{}.dictionary", std::process::id()));
        let _ = std::fs::remove_dir_all(&bundle);

        // 1) Seed bundle from template.
        create_dictionary_package(&bundle, &fixture_root.join("customized_template.plist"))
            .expect("create_dictionary_package");

        // 2) Add Body entries → returns body_ids.
        // Namespace declaration is REQUIRED — without it, `d:title` attributes
        // can't resolve and Dictionary.app silently renders an empty body.
        let entry_html = b"<d:entry xmlns:d=\"http://www.apple.com/DTDs/DictionaryService-1.0.rng\" id=\"die\xc4\x91ahit\" d:title=\"die\xc4\x91ahit\"><h1>die\xc4\x91ahit</h1><p><i>verb</i> \xe2\x80\x94 to inform.</p></d:entry>\n";
        let body_ids = build_body(
            &bundle,
            &[BodyEntry {
                bytes: entry_html.to_vec(),
            }],
        )
        .expect("build_body");
        eprintln!("body_ids = {:?}", body_ids);
        assert_eq!(body_ids.len(), 1);
        let body_id = body_ids[0];

        // 3) Add KeyText records pointing at that body_id (3 surface forms).
        let records = vec![
            IndexRecord {
                key_text: "dieđihit".into(),
                body_id: body_id as i64,
                flags: 0,
                title: "dieđihit".into(),
                anchor: String::new(),
                yomi: String::new(),
                entry_title: "dieđihit".into(),
            },
            IndexRecord {
                key_text: "dieđiheami".into(),
                body_id: body_id as i64,
                flags: 0,
                title: "dieđiheami (Action/Acc/Sg of dieđihit)".into(),
                anchor: String::new(),
                yomi: String::new(),
                entry_title: "dieđihit".into(),
            },
            IndexRecord {
                key_text: "dieđihuvvon".into(),
                body_id: body_id as i64,
                flags: 0,
                title: "dieđihuvvon (Pass/PrfPrc of dieđihit)".into(),
                anchor: String::new(),
                yomi: String::new(),
                entry_title: "dieđihit".into(),
            },
        ];
        build_index(&bundle, "KeyText.index", &records).expect("build_index");

        // Inventory the final bundle.
        let contents = bundle.join("Contents");
        let resources_dir = contents.join("Resources");
        for f in [
            "Info.plist",
            "Body.data",
            "KeyText.data",
            "KeyText.index",
            "EntryID.data",
            "EntryID.index",
        ] {
            let in_contents = contents.join(f).exists();
            let in_resources = resources_dir.join(f).exists();
            eprintln!(
                "  {:18} contents={}  Resources/={}",
                f, in_contents, in_resources
            );
        }
        eprintln!("INSTALL HINT:");
        eprintln!(
            "  cp -R '{}' ~/Library/Dictionaries/IdxFull.dictionary",
            bundle.display()
        );
    }

    /// Multi-entry test: 3 surface forms (lemma + 2 inflections, Sámi-style),
    /// confirming the per-record path scales beyond a single record.
    #[test]
    #[ignore = "uses CoreServices; run on demand"]
    fn idx_multi_record_smoke() {
        let fixture_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("fixtures")
            .join("01_one_key_a"); // reuse the schema; only records vary

        let bundle =
            std::env::temp_dir().join(format!("idx-multi-{}.dictionary", std::process::id()));
        let _ = std::fs::remove_dir_all(&bundle);

        // Bootstrap the bundle from the fixture's customized_template.plist.
        create_dictionary_package(&bundle, &fixture_root.join("customized_template.plist"))
            .expect("create_dictionary_package");

        // 3 records — same body id (all point at one entry).
        let records = vec![
            IndexRecord {
                key_text: "dieđihit".into(),
                body_id: 1,
                flags: 0,
                title: "dieđihit".into(),
                anchor: String::new(),
                yomi: String::new(),
                entry_title: "dieđihit".into(),
            },
            IndexRecord {
                key_text: "dieđiheami".into(),
                body_id: 1,
                flags: 0,
                title: "dieđiheami (Action/Acc/Sg of dieđihit)".into(),
                anchor: String::new(),
                yomi: String::new(),
                entry_title: "dieđihit".into(),
            },
            IndexRecord {
                key_text: "dieđihuvvon".into(),
                body_id: 1,
                flags: 0,
                title: "dieđihuvvon (Pass/PrfPrc of dieđihit)".into(),
                anchor: String::new(),
                yomi: String::new(),
                entry_title: "dieđihit".into(),
            },
        ];

        build_index(&bundle, "KeyText.index", &records).expect("build_index");

        let idx = bundle.join("Contents/KeyText.index");
        assert!(idx.exists(), "no KeyText.index emitted");
        let bytes = std::fs::read(&idx).unwrap();
        eprintln!(
            "multi-record KeyText.index: {} bytes at {}",
            bytes.len(),
            idx.display()
        );
        assert!(bytes.len() >= 64, "implausibly small index");
    }
}
