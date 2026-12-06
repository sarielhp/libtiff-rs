# Log: Milestone R0 — ABI and Consumer Inventory

- **Date:** 2026-12-06
- **Worker:** `opencode/tinsel-alpha-free` (`opencode run --auto --archived`)
- **Reviewer:** Gemini 4 Hydrogen (High)
- **Attempts:** 1 (~11m58s)
- **Deliverables:**
  - `compat/r0_abi_inventory.rb`
  - `compat/r0_abi_inventory.json`
  - `compat/r0_gap_analysis.md`

## Brief Summary

Tightly specified:
- Exact target library (`/usr/lib/x86_64-linux-gnu/libtiff.so.6`) and linker version script (`upstream/libtiff/libtiff/libtiff.map`)
- Exact installed consumer binaries (`pillow`, `imagemagick`, `gdal`, `poppler`, `libgeotiff`, `qtiff`; noting `libvips` not installed)
- Exact 5-tier classification rules (`tier1_core_read` .. `tier5_other`)
- Exact JSON schema fields and Markdown report sections
- Exact `upstream/image-tiff/src/` files to inspect, with strict rule to cite only verified symbols/files
- Required running `ruby-audit` and `compat/r0_abi_inventory.rb`

## Verification & What Checks Caught

- **Binary symbol cross-check (`nm -D --defined-only`, `readelf --dyn-syms -W`):** Confirmed 204 exported `FUNC` symbols matching `libtiff.map` (0 version mismatches; only map-only symbols are `_WIN32`-only `TIFFOpenW` / `TIFFOpenWExt`).
- **`upstream/image-tiff/src/` citations:** `grep -rn` verified all cited internal types/functions (`Group4Reader`, `OldDeflate`, `TileAttributes`, `MisalignedTileBoundaries`, `readout_for_size`, `rev_hpredict_nsamp`, `predict_f16`).
- **`ruby-audit`:** Passed on worker's output (34 methods compliant).
- **`ruby-static-analysis` (missed in brief):** Caught 3 RuboCop layout offenses in `compat/r0_abi_inventory.rb` (`Layout/ArrayAlignment` line 47, `Layout/MultilineMethodCallIndentation` lines 215 and 287).

## Reviewer / Human Edits

- Edited `compat/r0_abi_inventory.rb` lines 47, 214–216, and 286–287 to fix the 3 RuboCop layout offenses, then re-ran `ruby-audit`, `ruby-static-analysis`, and `./compat/r0_abi_inventory.rb` (all passed with exit 0).
- Accepted `compat/r0_abi_inventory.json` and `compat/r0_gap_analysis.md` without modification.

## Brief-Tuning Lessons for R1+

1. Explicitly instruct `tinsel-alpha-free` to run **both** `/home/sariel/prog/standards/ruby/bin/ruby-audit` and `/home/sariel/prog/standards/ruby/bin/ruby-static-analysis` on any Ruby scripts.
2. Explicitly specify `/tmp/sariel/libtiff/` for any temporary files (worker defaulted to `/tmp/opencode/`).
3. Keep exact paths, exact schemas, and exact verification commands in the brief; `tinsel-alpha-free` produced accurate, high-signal results when tightly constrained, though it briefly generated and self-corrected one stray non-ASCII token (`分发`) in prose.
