# divvun-macdict

Build macOS `Dictionary.app` bundles from Divvun / GiellaLT dictionary
sources. Inflected surface forms are enumerated via a generator FST so
arbitrary morphology resolves to the right lemma at lookup time.

Pure Rust. macOS only (links `CoreServices.framework`).

## Build

```sh
cargo build --release
```

## Run

```sh
./target/release/divvun-macdict build-sme-nob \
    <dict-sme-nob>            \
    <generator-gt-norm.hfstol> \
    <out-dir>                  \
    [--limit=N]
```

- `<dict-sme-nob>` — clone of [`giellalt/dict-sme-nob`](https://github.com/giellalt/dict-sme-nob).
- `<generator-gt-norm.hfstol>` — from a built GiellaLT `lang-sme`
  (`build/src/fst/generator-gt-norm.hfstol`).
- `<out-dir>` — receives `Nordsamisk-norsk ordbok.dictionary/`.

Install: copy the resulting bundle into `~/Library/Dictionaries/` and
restart Dictionary.app.

Other subcommands: `build` (one-entry smoke bundle), `enumerate
<generator> <lemma>…` (probe FST coverage), `inspect <bundle> <word>`
(verify via Apple's `DCS*` reader), `list`.

## Layout

- `dict-format` — pure-Rust bundle writer; calls Apple's `IDX*` symbols
  in `CoreServices` for `KeyText`/`EntryID`/`Body`.
- `dict-build` — XML ingest + per-lemma FST enumeration (rayon) + render.
- `dict-cli` — the `divvun-macdict` binary.
- `dict-re` — developer-only DDK driver for byte-diffing reference
  bundles. Not in the runtime path.
- `docs/format.md` — binary format notes.
