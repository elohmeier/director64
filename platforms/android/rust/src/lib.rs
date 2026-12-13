//! Android TV JNI host for Director64.
//!
//! Replaces `platforms/android/jni/{json,packs,decode,mixer,video,gl_renderer,main}.c`
//! with a single Rust crate that builds as:
//! - Android shared library (`cdylib`) for `armeabi-v7a`, `arm64-v8a`, and `x86_64`
//! - Host `staticlib` / `rlib` for Linux contract tests and Mesa GLES3 parity tests.

#![allow(non_camel_case_types)]

pub mod decode;
pub mod gl_renderer;
pub mod jni_main;
pub mod json;
pub mod mixer;
pub mod packs;
pub mod video;
