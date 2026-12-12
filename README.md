# ConvertKiller

[![CI](https://github.com/arrudagba/ConvertKiller/actions/workflows/ci.yml/badge.svg)](https://github.com/arrudagba/ConvertKiller/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

ConvertKiller is a file converter that runs entirely in the browser. The conversion engine is
written in Rust and compiled to WebAssembly, so files are processed on your device and are
never uploaded.

[Live demo](https://convert-killer.vercel.app)

## Features

- Local processing: no server, no uploads. A Content Security Policy blocks connections to
  any other origin.
- Batch conversion in parallel Web Workers, with per-file progress, cancellation and retry.
- Download files one by one or all together as a ZIP archive.
- Drag and drop, paste from the clipboard, or browse.
- Works with keyboard and screen readers.

## Supported formats

| Category | Input                                              | Output                              |
| -------- | -------------------------------------------------- | ----------------------------------- |
| Image    | PNG, JPG, WEBP, BMP, GIF, ICO, TIFF                | PNG, JPG, WEBP, BMP, GIF, ICO, TIFF |
| Audio    | MP3, WAV, FLAC, OGG (Vorbis), AAC, M4A (AAC, ALAC) | WAV (16-bit PCM)                    |

Known limitations:

- Animated GIF and WebP files are converted from their first frame only.
- WebP output is lossless.
- ICO output is resized to fit 256x256.
- Opus audio, video and documents are not supported yet.

## Getting started

### Prerequisites

- [Rust](https://rustup.rs) (stable). The toolchain and the `wasm32-unknown-unknown` target
  are installed automatically from `rust-toolchain.toml`.
- [wasm-bindgen-cli](https://github.com/wasm-bindgen/wasm-bindgen), the same version as
  `wasm-bindgen` in `Cargo.lock`:

  ```sh
  cargo install wasm-bindgen-cli --version 0.2.130 --locked
  ```

- Node.js 20.9 or later.

### Run locally

```sh
git clone https://github.com/arrudagba/ConvertKiller.git
cd ConvertKiller/apps/convert-killer
npm install
npm run dev
```

Open <http://localhost:3000>. The compiled engine is committed in `src/wasm/pkg`, so Rust is
only needed when you change the engine. To rebuild it:

```sh
npm run build:wasm
```

### Production build

```sh
npm run build
npm start
```

## Development

| Command                                  | Description                                    |
| ---------------------------------------- | ---------------------------------------------- |
| `cargo test --workspace`                 | Run the engine test suite                      |
| `cargo clippy --workspace --all-targets` | Lint the Rust code                             |
| `npm run build:wasm`                     | Compile the engine and regenerate the bindings |
| `npm run lint`                           | Lint the web app                               |
| `npm run typecheck`                      | Type-check the web app                         |
| `npm run format`                         | Format the web app with Prettier               |

npm commands run from `apps/convert-killer`. CI runs all of the checks above on every pull
request.

## Project structure

```
crates/
  core/            Format, error and Converter trait shared by all backends
  image/           Image backend (image crate)
  audio/           Audio backend (Symphonia decoder, streaming WAV writer)
  video/           Placeholder for a future video backend
wasm/bindings/     WebAssembly exports and the engine entry point
apps/convert-killer/
  src/config/      Format table shared with the engine tests (formats.json)
  src/workers/     Conversion and ZIP workers
  src/lib/         Worker pool, limits and helpers
  src/wasm/pkg/    Generated bindings (do not edit)
```

### How it works

The UI keeps a queue of jobs and hands each one to a pool of Web Workers. A worker reads the
file, loads the WebAssembly engine once, converts the bytes and posts back a `Blob`, so the
main thread never touches file contents. Large files run one at a time, and workers are
recycled after heavy jobs to return WebAssembly memory to the system.

`apps/convert-killer/src/config/formats.json` lists the formats the UI offers. The engine tests
check that every conversion offered there is supported by the engine, and vice versa.

## Contributing

Contributions are welcome. Please open an issue to discuss larger changes first.

1. Fork the repository and create a branch.
2. Make your change, with tests for engine changes.
3. Make sure `cargo test`, `cargo clippy` and `npm run lint` pass.
4. Open a pull request. Commit messages follow [Conventional Commits](https://www.conventionalcommits.org).

To add a format, implement it in the matching backend under `crates/`, register its extensions in
`wasm/bindings/src/engine.rs`, and add it to `formats.json`.

## License

ConvertKiller is released under the [MIT License](LICENSE). Third-party crates keep their own
licenses; notably Symphonia is MPL-2.0.
