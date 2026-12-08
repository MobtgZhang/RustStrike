# Third-Party Notice Sources

`THIRD_PARTY.tsv` lists Cargo dependencies for the package platform, their versions and declared licenses, and the notice files included in the archive. Some crate archives omit full notices. The packaging script supplements those crates using these upstream sources.

| Dependency | Upstream source |
| --- | --- |
| `dasp_sample 0.11.0` | `RustAudio/dasp` at `97c3bb9b2363c0b46ac1633858bf1054fd02a980`. Standard Apache 2.0 text from `spdx/license-list-data` tag `v3.28.0`. |
| `hexf-parse 0.2.1` | The crate declares `CC0-1.0`. Standard text from `spdx/license-list-data` tag `v3.28.0`. |
| `spirv 0.3.0+sdk-1.3.268.0` | `gfx-rs/rspirv` at `e91a5debc10c395b36db7721dfff6326d697a1e2`. |
| `wasmi` and internal crates `2.0.5` | `wasmi-labs/wasmi` at `b3e24c1ceb635df8248406784ff6970a550b8013`. |
| `wasmparser 0.228.0` | `bytecodealliance/wasm-tools` at `e66235859a6ec0502bf6f9dcc358953eda4cafcc`. |
| macOS `objc2` crates | `madsmtm/objc2`. Older MIT text from `4fc083f1c6d6784577e38b0ee8dbd344481e2fd2` and current notice from `8852b424193ca41602281b3d7540d7c8ed51e49a`. Standard Apache 2.0 and Zlib text from `spdx/license-list-data` tag `v3.28.0`. |

`block 0.1.6`, `dispatch 0.2.0`, and `malloc_buf 0.0.6` declare MIT in macOS dependency metadata. The corresponding upstream tags and registry archives omit the full copyright and permission notices. The `malloc_buf` upstream later added a notice at `d9a3e539642bd90e07df458d226b19cdfa606863`; applicability to `0.0.6` remains pending. Resolve these provenance items before public macOS distribution.
