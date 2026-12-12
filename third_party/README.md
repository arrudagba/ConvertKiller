# Third-party crates

Unmodified upstream code except for the patches listed here. Each directory keeps its
original license file.

| Crate | Version | License | Patch |
|---|---|---|---|
| [flacenc](https://github.com/yotarok/flacenc-rs) | 0.5.1 | Apache-2.0 | `mul_add` is replaced by a plain multiply and add on `wasm32` (`src/lpc.rs`, `src/coding.rs`). WebAssembly has no fused multiply-add instruction, so the call compiles to a software routine that took three quarters of the encoding time. |

To update a crate, copy the new release from `~/.cargo/registry/src`, re-apply the patch
and run `cargo test --workspace`.
