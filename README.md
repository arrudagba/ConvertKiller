<p align="center"><img src="docs/banner.png" alt="ConvertKiller logo" width="640"></p>

# ConvertKiller

[![CI](https://github.com/arrudagba/ConvertKiller/actions/workflows/ci.yml/badge.svg)](https://github.com/arrudagba/ConvertKiller/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

ConvertKiller is a file converter that runs entirely in the browser. The conversion engine is
written in Rust and compiled to WebAssembly, and videos use the browser's own codecs, so files
are processed on your device and are never uploaded.

[Live demo](https://convert-killer.vercel.app)

## Features

- Local processing: no server, no uploads. A Content Security Policy blocks connections to
  any other origin.
- Batch conversion in parallel Web Workers, with per-file progress, cancellation and retry.
- Download files one by one or all together as a ZIP archive.
- Photos come out upright (EXIF orientation is applied) and without their EXIF metadata,
  so GPS coordinates and camera details are not passed on. Color profiles are kept.
- Files are identified by their content, so misnamed files and files without an extension
  still convert.
- Animations keep every frame between GIF, animated WebP and APNG; audio keeps its bit
  depth, channel layout and exact length.
- Thumbnails for images and videos; click one to view the image or play the video.
- Drag and drop, paste from the clipboard, or browse.
- Works with keyboard and screen readers.

## Supported formats

| Category  | Input                                                          | Output                                              |
| --------- | -------------------------------------------------------------- | --------------------------------------------------- |
| Image     | PNG (and APNG), JPG, WEBP, HEIC, SVG, BMP, GIF, ICO, TIFF      | PNG, JPG, WEBP, AVIF, BMP, GIF, ICO, TIFF           |
| Audio     | MP3, WAV, FLAC, OGG (Vorbis, Opus), OPUS, AAC, M4A (AAC, ALAC) | MP3, WAV, FLAC, OGG (Vorbis), OPUS, AAC, M4A        |
| Video     | MP4, MOV, WEBM, MKV                                            | MP4, MOV, WEBM, MKV, any audio format, animated GIF |
| Documents | Markdown, HTML, TXT, DOCX, PPTX, PDF                           | Markdown, HTML, TXT, DOCX, PPTX, PDF, CSV (tables)  |
| Data      | JSON, YAML, TOML, CSV                                          | JSON, YAML, TOML, CSV, any document format (CSV)    |

A quality setting (default 85) applies to the lossy formats: JPG, WEBP, AVIF, MP3, OGG, OPUS,
AAC, M4A and video.

How each category is handled:

- **Images.** HEIC from iPhones and Android phones, including tiled, rotated, 10-bit and
  transparent images, decodes to the same pixels as libheif. 10-bit and 16-bit images stay
  16-bit in PNG and TIFF. SVG is rendered with resvg; text uses Liberation fonts, which have
  the metrics of Arial, Times New Roman and Courier New and are only downloaded when a file
  has text. Transparent areas become white in JPG. GIF output keeps up to 256 exact colors,
  or dithers photos.
- **Audio.** MP3 output carries a LAME tag and M4A an edit list, so players trim the encoder
  delay and the length matches the source to the sample. Surround is mixed down only for
  formats without it (MP3, Opus). Sample rates a format lacks are converted with a
  high-quality resampler.
- **Video.** Tracks are copied without re-encoding when the target container can hold them
  (an MP4 to MKV conversion takes a second and loses nothing). Otherwise video is encoded
  with the browser's WebCodecs: H.264 for MP4 and MOV, VP9 for WebM. Audio in MP4 and MOV is
  always AAC; browsers without an AAC encoder (Chrome on Linux, Firefox) use the engine's.
  Video to GIF makes a 10 fps, 480-pixel-wide animation of up to 60 seconds.
- **Documents and data.** Markdown becomes a standalone HTML page; HTML becomes Markdown or
  plain text without scripts and styles. Text in UTF-8, UTF-16 or Windows-1252 is read and
  written as UTF-8. CSV with commas, semicolons or tabs becomes a list of records; numbers
  are only inferred when nothing is lost, so `007` stays text.
- **Word, PowerPoint and PDF.** Converting between them keeps the look of the file. A
  presentation becomes a PDF page per slide, drawn like PowerPoint draws it: the master's
  and layout's backgrounds and graphics, theme colors and fonts, shapes (all the preset
  shapes and custom ones), gradients, pictures (including WMF and EMF clip art), tables
  with their style, charts, SmartArt and text with the formatting it inherits. A Word
  document becomes PDF pages laid out like Word lays them out: page size and margins of
  each section, styles, numbered and bulleted lists, tables with borders and shading,
  pictures, text boxes and shapes, headers and footers with page numbers, footnotes and
  the page background. Word pages and slides also become each other, and a PDF becomes
  slides or Word pages, with every text box, shape and picture placed where it was and
  the text still editable. Calibri and Cambria are drawn with Carlito and Caladea, which
  have the same metrics, so lines break where Office breaks them, and emoji are drawn with
  Noto Emoji (in one color); PDF output embeds its
  fonts as subsets, so text stays searchable and copyable, with bookmarks and clickable
  links.
- **Documents by structure.** Markdown, HTML, text and CSV have no layout of their own, so
  they keep their structure with Word, PowerPoint and PDF: headings, paragraphs, bold,
  italic, strikethrough, code, links, nested bulleted and numbered lists, quotes, tables
  with their column alignment, and PNG, JPEG and GIF images. Word headings are recognized
  by their built-in style, so documents written in any language work. A document becomes a
  presentation with a slide per top-level heading; PDF input is rebuilt into paragraphs,
  headings and lists from the position and size of its text. A CSV file becomes a table in
  any document, and the first table of a Markdown, HTML, Word or PowerPoint file can be
  saved as CSV.

Known limitations:

- Lossy WebP uses the browser's encoder. Safari cannot encode WebP, so it gets lossless WebP.
  Animated WebP output is lossless.
- Video output depends on the codecs the browser can encode; formats it can't write are not
  offered. AVI and MPEG input are not supported.
- Audio extracted from a video is decoded in memory: about 3 hours of stereo at most.
- ICO files contain the standard sizes (16 to 256 px) up to the size of the source.
- TOML has no null values and needs a table at the top level; CSV needs a list of records.
  Such conversions fail with an explanation.
- HEIC, SVG and AVIF are input-only or output-only as listed above.
- Word, PowerPoint and PDF conversions draw what the files hold but not every effect:
  shadows, glow, reflections, 3D, picture filters, text wrapping around floating pictures,
  multiple text columns, comments and speaker notes are left out, and fonts other than
  the Office and Liberation families are drawn with the closest of those. Charts are drawn
  from the values they store. Old `.doc` and `.ppt` files must be saved as `.docx` and
  `.pptx` first.
- Text in PDF files is read as text: scanned pages need OCR, which is not supported. A PDF
  that becomes a Word document keeps its pages as placed text boxes rather than flowing
  paragraphs. PDF output draws Latin, Greek and Cyrillic text; other scripts need fonts
  the app does not ship.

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

### Docker

The image compiles the engine from source, builds the app and serves it with Node.js as an
unprivileged user. Conversions still run in the browser of whoever opens the page.

```sh
docker build -t convertkiller .
docker run --rm -p 3000:3000 convertkiller
```

Or with Compose, which also makes the container read-only and drops its capabilities:

```sh
docker compose up -d
```

Open <http://localhost:3000>. Building the engine takes several minutes the first time; add
`--build-arg ENGINE=prebuilt` to use the WebAssembly modules committed in
`apps/convert-killer/src/wasm/pkg` instead.

## Development

| Command                                  | Description                                    |
| ---------------------------------------- | ---------------------------------------------- |
| `cargo test --workspace`                 | Run the engine test suite                      |
| `cargo clippy --workspace --all-targets` | Lint the Rust code                             |
| `npm run build:wasm`                     | Compile the engine and regenerate the bindings |
| `npm run build:wasm -- audio`            | Rebuild only the listed engine modules         |
| `npm run lint`                           | Lint the web app                               |
| `npm run typecheck`                      | Type-check the web app                         |
| `npm run format`                         | Format the web app with Prettier               |

npm commands run from `apps/convert-killer`. CI runs all of the checks above on every pull
request.

## Project structure

```
crates/
  core/            Format, error and Converter trait shared by all backends
  image/           Image backend (image crate; HEIC, SVG, GIF quantizer, animation encoders)
  audio/           Audio backend (Symphonia and opus-pure decoders; MP3, AAC, WAV, FLAC,
                   Vorbis and Opus encoders; resampler)
  document/        Documents (pulldown-cmark, htmd), Word and PowerPoint (quick-xml, zip),
                   PDF (pdf-extract, pdf-writer) and data (serde)
  video/           Extension point for a native video backend (video runs in the browser)
wasm/bindings/     WebAssembly exports and the engine entry point
third_party/       Patched copies of upstream crates (see its README)
apps/convert-killer/
  src/config/      Format table shared with the engine tests (formats.json)
  src/workers/     Conversion, video (WebCodecs) and ZIP workers
  src/lib/         Worker pool, content sniffing, limits and helpers
  src/wasm/pkg/    Generated bindings (do not edit)
  public/fonts/    Fonts for SVG text and PDF output (SIL Open Font License)
```

### How it works

The UI keeps a queue of jobs and hands each one to a pool of Web Workers. A worker reads the
file, loads the WebAssembly engine, converts the bytes and posts back a `Blob`, so the main
thread never touches file contents. Large files run one at a time, and workers are recycled
after heavy jobs to return WebAssembly memory to the system.

The engine is built seven times with different Cargo features, and a worker only downloads
the module a job needs:

| Module            | Contents                                        | Size (gzip) |
| ----------------- | ----------------------------------------------- | ----------- |
| `engine_image`    | Raster image codecs                             | 0.5 MB      |
| `engine_heic`     | `engine_image` plus the HEIC decoders           | 0.7 MB      |
| `engine_svg`      | `engine_image` plus the SVG renderer            | 1.4 MB      |
| `engine_avif`     | Every image decoder plus the AVIF encoder       | 2.2 MB      |
| `engine_audio`    | Audio decoders and encoders                     | 1.5 MB      |
| `engine_document` | Markdown, HTML, text, JSON, YAML, TOML and CSV  | 0.7 MB      |
| `engine_office`   | `engine_document` plus Word, PowerPoint and PDF | 1.9 MB      |

Videos are read in pieces with [Mediabunny](https://mediabunny.dev) and encoded with the
browser's WebCodecs, which are often hardware-accelerated; the engine supplies the GIF and
audio encoders the browser lacks.

Audio is decoded and encoded in a streaming fashion, so memory use is bounded by the size of
the output rather than the decoded signal.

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

ConvertKiller is released under the [MIT License](LICENSE). Third-party code keeps its own
license; notably Symphonia and Mediabunny are MPL-2.0, flacenc is Apache-2.0, opus-pure and
vorbis-enc are BSD-3-Clause, chelys (MP3 and AAC) and zune-heic are MIT, resvg is
Apache-2.0/MIT, and the Liberation, Carlito, Caladea and Noto Emoji fonts are under the SIL
Open Font License 1.1. The preset shape definitions come from the ECMA-376 standard.
