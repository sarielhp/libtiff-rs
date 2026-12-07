# Milestone R8 — Packaging & Toolchain Integration

## Summary

Added relocatable system staging, `pkg-config`, CMake configuration, and conflict-free static archive (`libtiff.a`) builds for the Rust `libtiff.so.6` drop-in replacement (`Version: 4.7.2`, `SONAME: libtiff.so.6`).

## Root Fix for Static Linking

Static archives (`.a`) do not support GNU ELF default symbol-version directives (`.symver X,X@@LIBTIFF_4.x`), which caused GNU `ld` multiple-definition `*IND*` errors when linking `target/release/libtiff.a`.

- Added feature `no-symver = []` to [`crates/tiff-ffi/Cargo.toml`](../crates/tiff-ffi/Cargo.toml).
- Consolidated each `.symver` table in `crates/tiff-ffi/src/{lib,color,field,handlers,stubs}.rs` into a single `#[cfg(not(feature = "no-symver"))] core::arch::global_asm!(...)` block at module scope so normal builds emit all `204/204` versioned `LIBTIFF_4.*` ELF symbols, while `cargo rustc --release --offline -p tiff-ffi --features no-symver --crate-type staticlib` produces a relocatable static archive bundling `libtiff_trampoline.a` (`TIFFGetField`, `TIFFSetField`, `TIFFGetFieldDefaulted`).

## Staging & Packaging Tooling (`tools/package.rb`)

- `ruby tools/package.rb [--prefix PATH] [--skip-build] [--no-strip]` (defaults to `target/stage`):
  - Builds versioned shared library `libtiff.so` -> `<prefix>/lib/libtiff.so.6.3.0` (with `libtiff.so.6` and `libtiff.so` symlinks, `strip --strip-unneeded`, `3,881,712` bytes, `DT_NEEDED`: only `libgcc_s.so.1`, `libm.so.6`, `libc.so.6`, `ld-linux-x86-64.so.2`).
  - Builds unversioned static library `libtiff.a` -> `<prefix>/lib/libtiff.a` (`strip -g`, `24,680,922` bytes).
  - Stages all 4 public C headers (`tiff.h`, `tiffio.h`, `tiffvers.h`, `tiffconf.h`) from `include/` into `<prefix>/include/`.
  - Writes relocatable `<prefix>/lib/pkgconfig/libtiff-4.pc` (`prefix=${pcfiledir}/../..`, `Version: 4.7.2`, `Libs: -L${libdir} -ltiff`, `Libs.private: -lm -lpthread -ldl`).
  - Writes relocatable `<prefix>/lib/cmake/tiff/{tiff-config.cmake,tiff-config-version.cmake}` exposing `TIFF::TIFF`, `TIFF_INCLUDE_DIRS`, `TIFF_LIBRARIES`, and `TIFF_VERSION_STRING`.

## Verification Results

- `ruby compat/r8_package_verify.rb`: `R8_PACKAGE_VERIFY_OK symbols=204/204 headers=4/4 shared=ok static=ok cmake=ok`
  - Shared `pkg-config` C (`compat/r6_204_symbols.c`, `compat/r6b_codecs_oracle.c`) + C++ (`g++`) consumers compiled, resolved staged `<prefix>/lib/libtiff.so.6`, and passed.
  - Static `-static` `pkg-config --static` consumers (`compat/r6d_mt_edge.c` 8-thread concurrency, `compat/r6d_edge_oracle.c`) linked without any dynamic section (`readelf -d`) and passed.
  - CMake `find_package(TIFF CONFIG REQUIRED)` built and executed `TIFF::TIFF` consumer cleanly.
  - `readelf --dyn-syms -W` matched all `204/204` symbol names and `LIBTIFF_4.*` versions against `/usr/lib/x86_64-linux-gnu/libtiff.so.6`; all 4 staged headers matched `/usr/include/x86_64-linux-gnu/` SHA-256 digests.
- Ruby engineering standards checks (`ruby-audit` + `ruby-static-analysis`) passed with 0 offenses on `tools/package.rb` and `compat/r8_package_verify.rb`.
- Full workspace & regression suites passed after all code changes: `cargo test --workspace --offline` (`101` tests: `64` core unit, `16` decode, `3` oracle parity, `7` synthetic, `9` write, `2` FFI unit), `compat/r6a_api_verify.rb`, `compat/r6c_ecosystem_verify.rb`, and `compat/r6d_compat_verify.rb`.
