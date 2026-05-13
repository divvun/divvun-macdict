//! `EntryID.{index,data}` — entry-id heap and address index.
//!
//! Maps stable entry ids (referenced as `id="..."` in the entry XML) to
//! `Body.data` article addresses, used by the `x-dictionary:r:<id>` link
//! resolution path inside Dictionary.app.
//!
//! Format details under-documented in community RE work — Phase 1.5 derives
//! them by feeding `~/Dictionary Development Kit/bin/build_reference_index`
//! controlled inputs and reading the resulting bytes.
//!
//! Module is currently a stub.
