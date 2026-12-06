//! Build script: compile `../trampoline.c` (the C varargs shims) and
//! link the cdylib with the libtiff version script and `libtiff.so.6`
//! SONAME.
//!
//! Note on symbol versions: rustc links a cdylib with its own
//! generated anonymous version script ahead of this one, under which
//! rust-lld keeps Rust-defined symbols unversioned. The Rust-defined
//! entry points therefore also carry `.symver` directives in their
//! defining modules (matching `libtiff.map`), which pin the
//! `LIBTIFF_*` versions in the object files themselves; the twelve
//! C-defined varargs entry points take their versions from the
//! version script below.

use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    // crates/tiff-ffi/../trampoline.c and crates/tiff-ffi/libtiff.map
    let trampoline = manifest_dir.join("../trampoline.c");
    let map_file = manifest_dir.join("libtiff.map");
    let include_dir = manifest_dir.join("../../include");

    cc::Build::new()
        .file(&trampoline)
        .include(&include_dir)
        .compile("tiff_trampoline");

    println!("cargo:rerun-if-changed=../trampoline.c");
    println!("cargo:rerun-if-changed=libtiff.map");
    println!("cargo:rerun-if-changed={}", trampoline.display());
    println!("cargo:rerun-if-changed={}", map_file.display());
    println!(
        "cargo:rustc-cdylib-link-arg=-Wl,--version-script={}",
        map_file.display()
    );
    println!("cargo:rustc-cdylib-link-arg=-Wl,-soname,libtiff.so.6");
}
