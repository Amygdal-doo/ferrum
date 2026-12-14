# WASM grammar test fixture

A tree-sitter grammar compiled to WebAssembly, for the tests of extension
languages (`src/ext_language/tests.rs`). Checked in so the tests need no
WASM toolchain and no network.

| File | Source |
|---|---|
| `tree-sitter-json.wasm` | Release asset of [tree-sitter-json v0.24.8](https://github.com/tree-sitter/tree-sitter-json/releases/tag/v0.24.8): `https://github.com/tree-sitter/tree-sitter-json/releases/download/v0.24.8/tree-sitter-json.wasm`, unchanged. SHA-256 `d2119fb98d5912719b13f9458574f8608d2d29dfbe45f6be1f860ea1fe2a2405`. Exports `tree_sitter_json`. |
| `highlights.scm` | `queries/highlights.scm` of the same tag, unchanged. |
| `LICENSE` | The grammar's licence: MIT, Copyright (c) 2014 Max Brunsfeld. |

To refresh, download the release asset and the query file of a newer tag
and update the checksum above.
