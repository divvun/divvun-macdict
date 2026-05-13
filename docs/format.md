# `.dictionary` bundle format

Phase 0 archeology notes. Anchored to two on-system reference bundles whose contents we treat as **read-only inspection material only — not vendored**:

| Bundle | Asset hash | Purpose |
| --- | --- | --- |
| New Oxford American Dictionary | `b9e021ec5ecf0a0a52e39cb5471a0492a0b82f97` | Primary write-format reference (large, well-formed, English) |
| Oxford Dictionary of English | `426a6945540e15c1f71962348bf67feccbe06f6e` | `fs_usage` trace target (`~/fsusage.txt`) |

Both live under `/System/Library/AssetsV2/com_apple_MobileAsset_DictionaryServices_dictionary3macOS/<hash>.asset/AssetData/<Bundle Name>.dictionary/`.

Primary external references:
- pyglossary's working AppleDict reader: `/tmp/pyglossary-appledict/{reader,appledict_file_tools,appledict_properties,article_address,key_data}.py` (snapshot from `ilius/pyglossary` master). Implements read-side. **No** support for `KeyText.index` or `EntryID.{index,data}` — pyglossary iterates `KeyText.data` linearly.
- https://josephg.com/blog/reverse-engineering-apple-dictionaries/ (speculative, structural intuitions).
- https://fmentzer.github.io/posts/2020/dictionary/ (Body.data zlib confirmation).

## Bundle directory layout

Two flavours seen in the wild:

**Flavour A — typical English** (NOAD, Oxford English):
```
<Bundle>.dictionary/
  Contents/
    Info.plist
    Resources/
      Body.data
      KeyText.data
      KeyText.index
      EntryID.data
      EntryID.index
      DefaultStyle.css
      <lang>.lproj/InfoPlist.strings
```

**Flavour B — UI-localised** (Apple Dictionary):
```
<Bundle>.dictionary/
  Contents/
    Info.plist
    Resources/
      AppleDictionary.css
      <lang>.lproj/{Body.data, KeyText.data, KeyText.index, EntryID.data, EntryID.index, …}
```

We target Flavour A for v1 (one bundle per language pair, no UI localisation).

## Universal: 64-byte header

Every binary file (`Body.data`, `KeyText.{index,data}`, `EntryID.{index,data}`) starts with **64 bytes of `0x00`**. All addressing within the file is computed from offset `0x40` onwards. Pyglossary names this `APPLEDICT_FILE_OFFSET = 0x40` (`appledict_file_tools.py:34`).

## Header detection: the `(0, -1)` shibboleth

At offset `0x40`, the file kind is detected by reading:
- `limit: i32 LE` at `0x40..0x44`
- `intpair: (i32, i32) LE` at `0x44..0x4C`

If `intpair == (0, -1)` (bytes `00 00 00 00 FF FF FF FF`) → **"data-style" file**. Payload starts at `0x60`. `limit` is the absolute offset (from start-of-file? from 0x40?) at which the payload ends.

Otherwise → **"index-style" file**. Payload starts at `0x44`. The intpair is the first record's metadata (varies by file type).

Empirical (NOAD):

| File | bytes `0x40..0x4C` | classification | data start |
| --- | --- | --- | --- |
| `Body.data` | `2e 3f 93 01` `00 00 00 00 ff ff ff ff` | data | `0x60` |
| `EntryID.data` | `46 7f 06 00` `00 00 00 00 ff ff ff ff` | data | `0x60` |
| `KeyText.data` | `08 c0 3d 00` `00 20 00 00 fa 1f 00 00` | index | `0x44` |
| `KeyText.index` | `01 00 00 00` `1b 00 00 00 d4 54 06 00` | index | `0x44` |
| `EntryID.index` | `01 00 00 00` `1b 00 00 00 68 47 00 00` | index | `0x44` |

Note: `KeyText.data` is "index-style" by this rule despite holding the morphology *records*. The naming convention vs. the framing convention don't line up — don't trust file names.

## Common atomics

- All multi-byte integers are little-endian.
- Strings inside the data files are **UTF-16 LE**, prefixed by `u16 LE` length **in bytes** (so the character count is `len/2`).
- Compression is zlib (`78 9c`/`78 da` magic), per-section.

## `Body.data` — entry storage

After the 64-byte header and `(0, -1)` intpair (so payload starts at `0x60`), `Body.data` is a sequence of sections.

Each section starts at a section offset and contains:

```
+0x00  next_section_jump : i32 LE          // advance section_offset by (this + 4)
+0x04  data_byte_len     : i32 LE
+0x08  decompressed_byte_len : i32 LE      // present iff body_compression_type > 0
+0x0C  zlib stream                         // (data_byte_len - 4) bytes
                                           // OR raw bytes when uncompressed
```

When uncompressed, omit the `decompressed_byte_len` field and the chunk buffer is `data_byte_len` raw bytes (`reader.py:683-690`).

Decompressing the chunk buffer yields a sequence of entry chunks. Each chunk is an opaque `<d:entry…</d:entry>\n` byte slice, optionally preceded by a `i32 LE` length prefix:

- `pyglossary` searches the first 12 bytes of `buffer[pos..]` for `<d:entry`.
- If the marker is at offset 0 of the slice → no length prefix.
- Otherwise, the bytes before `<d:entry` (left-padded with zeros to 4 bytes) are an `i32 LE` chunk byte length (`reader.py:328-355`).

Empirical (NOAD): `Body.data[0x60..]` reads `4d 80 00 00 49 80 00 00 67 55 04 00 78 da …` → `next_section_jump=0x804d`, `data_byte_len=0x8049`, `decompressed_byte_len=0x45567`, then a zlib stream — confirms compressed-flavour body sections.

Per-section advance: `section_offset += next_section_jump + 4`.

## `KeyText.data` — surface-form / morphology records

Payload starts at `0x44`. First read, when the index is compressed (`key_text_compression_type > 0` per `Info.plist`):

```
+0x00  section_length : i32 LE         // section stride; sections live at multiples of this from 0x44
```

Then sections, each starting with:

```
+0x00  compressed_byte_len    : i32 LE
+0x04  decompressed_byte_len  : i32 LE
+0x08  zlib stream            // (compressed_byte_len - 4) bytes
```

Both lengths zero ⇒ end of file. Advance: `section_offset += max(section_length, compressed_byte_len + 4)`.

When `key_text_compression_type == 0`, the file from `0x40` onwards is read raw (no per-section zlib) — the structure below applies directly.

### Decompressed section content

Each decompressed section is a flat list of lexeme records:

```
+0x00  next_section_jump : i32 LE          // section advance, like Body.data
+0x04  big_len           : i32 LE          // present iff key_text_compression_type == 0
+0x?   wordFormCount     : u16 LE          // number of lexemes in section
       per lexeme:
         skip 2 bytes                       // observed values: 0, 22, 24, 28 (purpose unclear)
         small_len       : u16 LE           // loop reading u16s until small_len != 0
                                            // sets next_lexeme_offset = current_pos + small_len
         article address (one of):
           when body_has_sections:
             chunkOffset    : i32 LE
             sectionOffset  : i32 LE
           otherwise:
             sectionOffset  : i32 LE        // chunkOffset = 0
         priorityAndParentalControl : u16 LE   // when key_text_fixed_fields == ["DCSPrivateFlag"]
         per IDXVariableDataField:
           word_form_len   : u16 LE          // bytes
           word_form       : utf16le[word_form_len]
       (next lexeme starts at next_lexeme_offset)
```

`priorityAndParentalControl` packing (`reader.py:563-575`):
- bit 0: parental-control flag
- bits 1..=4: priority (`d:priority` 0..9)
- bits 5..=6: language-pair direction (0x00..0x1f → first lang in `DCSDictionaryLanguages`, 0x20..0x3f → second lang, …)

`IDXVariableDataField` order is determined by `Info.plist` and is typically `["DCSKeyword", "DCSHeadword", "DCSEntryTitle", "DCSAnchor", "DCSYomiWord"]`. The XML-side mapping (`key_data.py:60-76`):

| Variable field | XML attribute | Purpose |
| --- | --- | --- |
| `DCSKeyword` | `d:value` | Surface key the user types — what's matched. |
| `DCSHeadword` | `d:title` | Display text in the search-result list. |
| `DCSEntryTitle` | `d:DCSEntryTitle` | Article title shown when the entry opens. |
| `DCSAnchor` | `d:anchor` | Optional in-entry anchor for sub-section linking. |
| `DCSYomiWord` | `d:yomi` | Japanese reading. |

**This is the mapping that makes the per-lemma + inline `<d:index>` design work**: every `<d:index d:value="…" d:title="…" d:DCSEntryTitle="…"/>` inside an entry produces one of these `KeyText.data` records pointing at the entry's `Body.data` chunk.

## `KeyText.index` — RE in progress

### Two formats: 10.5 and 10.11

Apple's DDK builds different file shapes depending on the `-v` flag. Empirical (verified 2026-05-08, comparing DDK output against NOAD):

- **10.5 format** (DDK default): magic `"eirt"` (= `"trie"` LE) at `0x40`, file padded to 4096-byte (`0x1000`) pages.
- **10.11 format** (NOAD, DDK with `-v 3`): no `"eirt"` magic; first `i32` at `0x40` is `1`, then offsets/sizes.

Modern Dictionary.app **accepts both** (verified by user with a DDK-built 10.5-format bundle). We target 10.5 — simpler to RE and ships everywhere.

### 10.5 file structure (1-key bundle)

Total file size: 4160 bytes = 64-byte zero header + 4096-byte page.

```
0x00..0x40   universal zero header
0x40         "eirt"  (4 bytes)                 // magic = "trie" LE
0x44         0x10    (i32 LE, = 16)            // header size? always 16
0x48         0x00010101 (i32 LE)               // version/flags? constant across all cases
0x4C         <varies> (i32 LE)                 // size or offset — see table below
0x50         0x00000000 (i32 LE)
0x54         0x00000000 (i32 LE)
0x58         0x00000001 (i32 LE)               // section count? always 1 for our cases
0x5C         0x00000000 (i32 LE)
0x60..0x360  768 bytes of zeros                // reserved area
0x360..      trie node data
0x???..0x1040  zero pad to next 4KB boundary
```

Empirical values at `0x4C` across hand-crafted cases (`fixtures/` directory):

| Case | Keys | Value at `0x4C` (hex / dec) |
|------|------|-----------------------------|
| `01_one_key_a` | `["a"]` | `0x65` (101) |
| `02_one_key_aa` | `["aa"]` | `0x67` (103) |
| `03_two_disjoint_a_b` | `["a","b"]` | `0x68` (104) |
| `04_two_shared_prefix_abc_abd` | `["abc","abd"]` | `0x6c` (108) |
| `05_two_prefix_chain_ab_abc` | `["ab","abc"]` | `0xcb` (203) |
| `06_chain_a_ab_abc_abcd` | `["a","ab","abc","abcd"]` | `0xce` (206) |

Looks like a byte-length/offset that scales with key count + structure — not simply key count, since cases 5-6 jump significantly. Likely "size of trie data segment in bytes."

### Trie node data — observed at `0x360..`

Case 01 (`["a"]`) at offset `0x360`:
```
0x360: 00 00 00 00 00 00 00 00 63 00 00 00 01 00 00 00
0x370: 65 00 00 00 63 00 00 00 e0 ff ff ff 64 00 00 00
```

Decoded as `i32 LE` words: `0, 0, 99, 1, 101, 99, -32, 100, ...`

Case 03 (`["a","b"]`) at `0x360`:
```
0x368: 64 00 00 00 01 00 00 00 66 00 00 00 01 00 00 00
0x378: 66 00 00 00 63 00 00 00 e0 ff ff ff 65 00 00 00
0x388: 68 00 00 00 64 00 00 00 be ff ff ff 67 00 00 00
```

Words: `100, 1, 102, 1, 102, 99, -32, 101, 104, 100, -66, 103, ...`

Pattern: small integers in the 99-110 range plus negative `-32`/`-66` offsets — looks like (size, child_count, child_offset/size, ...) record format with negative offsets being relative back-pointers.

### Discovery: trie nodes live at `0x60 + 8 * key_first_byte`

Empirical from cases 01 (`["a"]`), 11 (`["b"]`), 13 (`["x"]`):
- 'a' (0x61) → trie data at 0x368 = 0x60 + 8 × 0x61 ✓
- 'b' (0x62) → 0x370 = 0x60 + 8 × 0x62 ✓
- 'x' (0x78) → 0x420 = 0x60 + 8 × 0x78 ✓

So **`KeyText.index` is a 256-slot direct-indexed character table**:
- `0x60..0x860` is a 256-entry × 8-byte (= 2KB) array.
- Slot `N` is at `0x60 + 8 * N`, contains 2 × `i32 LE` words.
- `N` = first byte of key in UTF-16 LE (= low byte of code point for BMP).

For non-ASCII keys (case 08): `đ` (U+0111) lands at slot 0x11; `ø` (U+00F8) at slot 0xF8 — confirms the indexing scheme.

Single-key bundle for character `c` produces 3 contiguous slot records: at slots `c`, `c+1`, `c+2`. Values relate to `c` by simple offsets (`c+2`, `c+3`, `c+4`).

Per-key cost: 2 records added per additional character. Two-key disjoint adds extra slot entries at second key's first-char slot.

**Node-record encoding still partially undocumented** — slot values are inter-slot pointers + flags + back-references (negative offsets), but the exact transition semantics aren't fully cracked yet.

### Better path: call `IDX*` directly via CoreServices.framework

While inspecting `~/Dictionary Development Kit/bin/build_key_index`:
- It's a thin (~200 lines) wrapper that links **`/System/Library/Frameworks/CoreServices.framework`** for the trie-building work.
- Three symbols imported from CoreServices via `dyld_info -imports`:
  - `IDXCreateIndexObject` — creates the index handle.
  - `IDXBuildIndexWithRecords` — populates it.
  - `IDXCreateFlattenData` — serializes to bytes.

These symbols ship on every macOS (CoreServices is a system framework that Dictionary.app already links). We can call them from Rust via FFI and skip RE'ing the trie format entirely.

Approximate signatures from disassembly of `build_key_index` (x86_64 main + record-loader):

```c
typedef void *IDXIndexRef;

// Args: CFAllocator (NULL), index-properties NSDictionary, .dictionary NSURL.
IDXIndexRef IDXCreateIndexObject(CFAllocatorRef alloc,
                                  NSDictionary *properties,
                                  NSURL *bundleUrl);

// Args: index handle, records NSArray, alloc_init'd helper, NULL.
Boolean IDXBuildIndexWithRecords(IDXIndexRef index,
                                  NSArray *records,
                                  id helper,
                                  void *reserved);

// Args: index handle. Returns NSData with the on-disk bytes.
NSData *IDXCreateFlattenData(IDXIndexRef index);
```

`properties` matches the shape of one entry in `IDXDictionaryIndexes` from `Info.plist` (with `IDXIndexAccessMethod`, `IDXIndexDataFields`, `TrieAuxiliaryDataOptions`, etc.).

Records (per `build_key_index --help`): 7-field rows of `key_text\tbody_id\tflags\ttitle\tanchor\tyomi\tentry_title`.

### EntryID.{index,data}

Trivial bundles have a 64-byte all-zero `EntryID.data` and a stub `EntryID.index`. **EntryID is effectively optional when our entries have no internal `<a href="x-dictionary:r:…">` cross-references.** Since our Sámi bundle won't have intra-bundle hyperlinks in v1, we can omit EntryID entirely — or use the same `IDX*` API to build it, since the format is presumably the same.

## `EntryID.{index,data}` — *unresolved*

`EntryID.data` follows the `(0, -1)` data-style header. Payload at `0x60` for NOAD:

```
0x60: 12 00 00 00 0e 00 00 00 01 00 00 00 08 00 a2 cd …
```

Looks like fixed-size records (12 bytes? 16?). Used for `x-dictionary:r:<id>` link resolution within Dictionary.app — i.e. cross-entry hyperlinks. v1 may not need this if our `<d:entry>` content has no internal anchors.

`EntryID.index` is index-style with the same `01 00 00 00 1b 00 00 00 …` shape as `KeyText.index`.

Same option (2) applies — try empty/minimal `EntryID.{index,data}` first and see if Dictionary.app still loads the bundle.

## `Info.plist` — format-flavour driver

Top-level keys observed in NOAD:

| Key | Purpose | Typical / NOAD value |
| --- | --- | --- |
| `CFBundleDisplayName` | Shown in Dictionary.app's source list. | "Sámi—Norwegian" |
| `CFBundleIdentifier` | Reverse-DNS bundle id. | `no.divvun.dictionary.sme-nob` |
| `IDXDictionaryVersion` | Format version. NOAD = 3. | 3 |
| `IDXDictionaryIndexes` | Array; one entry per index (Trie or Heap). | (see below) |
| `DCSDictionaryCSS` | Stylesheet filename. | "DefaultStyle.css" |
| `DCSDictionaryLanguages` | Array of `{DCSDictionaryDescriptionLanguage, DCSDictionaryIndexLanguage}` pairs — drives the lang-direction encoding in `priorityAndParentalControl`. | per pair |
| `DCSDictionaryCopyright` | Free-text. | |
| `DCSDictionaryManufacturerName` | "Divvun". | |
| `DCSBuildToolVersion` | NOAD = 3. | 3 |
| `DCSDictionaryUseSystemAppearance` | Bool. | true |
| `DCSDictionaryDefaultPrefs` | Dict (e.g. pronunciation defaults). | optional |

`IDXDictionaryIndexes` is an **array of index descriptors**, *not* a fixed-positional triple. Each descriptor has an `IDXIndexAccessMethod` (`com.apple.TrieAccessMethod` or `com.apple.HeapAccessMethod`), an `IDXIndexName`, an `IDXIndexPath` (relative path to the index file under `Contents/Resources/`), and field-layout sub-dicts. Index discovery is name-based via `IDXIndexName`.

NOAD ships three:

### `DCSKeywordIndex` (Trie) → `KeyText.{index,data}`

```yaml
IDXIndexAccessMethod: com.apple.TrieAccessMethod
IDXIndexBigEndian: false
IDXIndexPath: KeyText.index
IDXIndexKeyMatchingMethods: [IDXExactMatch, IDXPrefixMatch, IDXCommonPrefixMatch, IDXWildcardMatch, IDXAllMatch]
IDXIndexDataFields:
  IDXExternalDataFields:
    - { IDXDataFieldName: DCSExternalBodyID, IDXDataSize: 8, IDXIndexName: DCSBodyDataIndex }
  IDXFixedDataFields:
    - { IDXDataFieldName: DCSPrivateFlag, IDXDataSize: 2 }
  IDXVariableDataFields:
    - { IDXDataFieldName: DCSKeyword, IDXDataSizeLength: 2 }
    - { IDXDataFieldName: DCSHeadword, IDXDataSizeLength: 2 }
    - { IDXDataFieldName: DCSEntryTitle, IDXDataSizeLength: 2 }
    - { IDXDataFieldName: DCSAnchor, IDXDataSizeLength: 2 }
    - { IDXDataFieldName: DCSYomiWord, IDXDataSizeLength: 2 }
TrieAuxiliaryDataOptions:
  HeapDataCompressionType: 3      # NOTE: pyglossary expects 0/1/2; NOAD uses 3
  IDXIndexPath: KeyText.data
TrieIndexCompressionType: 1
```

`IDXExternalDataFields[0].IDXDataSize: 8` ⇒ article addresses are `(chunkOffset, sectionOffset)` 8-byte pairs (`body_has_sections = true`).

### `DCSReferenceIndex` (Trie) → `EntryID.{index,data}`

```yaml
IDXIndexAccessMethod: com.apple.TrieAccessMethod
IDXIndexPath: EntryID.index
IDXIndexKeyMatchingMethods: [IDXExactMatch]   # only exact match
IDXIndexDataFields:
  IDXExternalDataFields:
    - { IDXDataFieldName: DCSExternalBodyID, IDXDataSize: 8 }
TrieAuxiliaryDataOptions:
  IDXIndexPath: EntryID.data
TrieIndexCompressionType: 1
```

No variable / fixed fields. Used for `x-dictionary:r:<id>` link resolution. **Drop for v1** if entries have no cross-entry anchors.

### `DCSBodyDataIndex` (Heap) → `Body.data`

```yaml
IDXIndexAccessMethod: com.apple.HeapAccessMethod
IDXIndexPath: Body.data
HeapDataCompressionType: 2
IDXIndexDataFields:
  IDXVariableDataFields:
    - { IDXDataFieldName: DCSBodyData, IDXDataSizeLength: 4 }
IDXIndexSupportDataID: true
```

This is the entry storage. Heap access method = "addressed by article address from elsewhere", not searchable on its own. `HeapDataCompressionType: 2` matches pyglossary's documented zlib variant.

### Compression-type values

`HeapDataCompressionType` and `TrieIndexCompressionType` aren't well-documented. Observed values:
- **0** — uncompressed (pyglossary's "raw" path).
- **1** — pyglossary "compressed" path. Trie index variant.
- **2** — zlib-compressed (pyglossary's body path; NOAD uses for `Body.data`).
- **3** — used by NOAD for `KeyText.data`. Pyglossary's `> 0` check treats it as compressed; specific framing TBD via experiment.

The minimum we need to *write* is 0 (uncompressed) for everything. We can avoid type-3 entirely on our side.

## Open questions

1. **KeyText.index format**: full RE, or empty-file experiment first.
2. **EntryID.{index,data} necessity**: required, or only for cross-entry hyperlinks we don't use?
3. **Section-stride alignment in KeyText.data**: confirm whether `section_length` from the header *forces* alignment, or whether `compressed_byte_len + 4` is sometimes greater (the `max()` in pyglossary's loop suggests the latter is possible).
4. **`limit` semantics on data-style files**: from pyglossary, it bounds the section walk on `Body.data` and `EntryID.data`. Confirm by walking NOAD's `Body.data` end-to-end with our parser.
