# Test extension

The source of `../fixtures/guest.wasm`, the component the extension host's
tests run (`src/tests.rs`). The `.wasm` is checked in so the tests and CI
need no WebAssembly toolchain.

Each `run-command` name exercises one import (`read`, `which`, `http`,
`download`, `spawn`, `notify`), the WASI sandbox (`wasi-read`, `wasi-write`,
`work-write`, `escape`) or a way to misbehave (`spin` runs out of fuel,
`grow` hits the memory cap, `panic` traps).

Rebuild after changing it or the WIT world:

```sh
rustup target add wasm32-wasip2
cargo build --release --target wasm32-wasip2
cp target/wasm32-wasip2/release/ferrum_test_extension.wasm ../fixtures/guest.wasm
```

Built with rustc 1.99.1 and wit-bindgen 0.51 (see `Cargo.lock`).
Licence: MIT OR Apache-2.0, as the rest of Ferrum.
