//! Portable Director64 runtime engine.
//!
//! Exports C-ABI symbols matching the legacy headers in `runtime/*/` so all
//! existing native contract tests (`tests/native/`) verify every ported
//! subsystem incrementally with zero behavioral drift.

#![allow(non_camel_case_types)]

pub mod c_abi;
pub mod c_alloc;
pub mod c_helpers;
pub mod compositor;
mod diagnostics;
pub mod director;
pub mod flash;
pub mod interaction;
pub mod lingo;
pub mod package;
pub mod packed_asset;
pub mod printing;
pub mod profile;
pub mod session_input;
pub mod storage;
pub mod web_runtime;

#[cfg(test)]
mod api_contract_test;
