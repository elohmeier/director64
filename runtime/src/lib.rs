//! Portable Director64 runtime engine.
//!
//! Exports C-ABI symbols matching the legacy headers in `runtime/*/` so all
//! existing native contract tests (`tests/native/`) verify every ported
//! subsystem incrementally with zero behavioral drift.

#![allow(non_camel_case_types)]

pub mod c_alloc;
pub mod compositor;
pub mod director;
pub mod interaction;
pub mod packed_asset;
