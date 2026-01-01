# ConvertKiller

**100% client-side file conversion powered by WebAssembly**

[![Rust](https://img.shields.io/badge/rust-1.92%2B-orange.svg)](https://www.rust-lang.org/)
[![WebAssembly](https://img.shields.io/badge/WebAssembly-enabled-blue.svg)](https://webassembly.org/)
[![Next.js](https://img.shields.io/badge/Next.js-16.1-black.svg)](https://nextjs.org/)
[![License](https://img.shields.io/badge/license-MIT-green.svg)](LICENSE)

Fast, private, and secure file format conversion that runs entirely in your browser. No uploads, no servers, no tracking.

[Live Demo](https://convert-killer.vercel.app) | [Contributing](#contributing)

---

## ✨ Features

- **🔒 100% Local Processing**: Your files never leave your browser. Zero uploads, complete privacy.
- **⚡ WebAssembly Performance**: Native-speed conversion using Rust compiled to WASM.
- **🎨 7 Image Formats**: PNG, JPG, WEBP, BMP, GIF, ICO, TIFF
- **🎵 6 Audio Formats**: MP3, WAV, FLAC, OGG, AAC, M4A → WAV output
- **🔄 Batch Processing**: Convert multiple files simultaneously (up to 2 concurrent jobs)
- **♻️ Job Re-conversion**: Change output format and reconvert without re-uploading
- **📊 Real-time Status**: Visual feedback with animated progress indicators
- **💾 Smart Memory Management**: Automatic cleanup of download URLs and zero-copy where possible

---

## 🚀 Quick Start

### Prerequisites

- **Rust** 1.92.0 or higher
- **Node.js** 18.x or higher
- **wasm-bindgen-cli** 0.2.106

```bash
# Install Rust (if not already installed)
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

# Add WASM target
rustup target add wasm32-unknown-unknown

# Install wasm-bindgen-cli
cargo install wasm-bindgen-cli --version 0.2.106
```

### Build WASM

```bash
# Navigate to Rust workspace
cd crates

# Compile to WebAssembly (release mode)
cargo build --target wasm32-unknown-unknown --release -p wasm-bindings

# Generate JavaScript bindings
wasm-bindgen target/wasm32-unknown-unknown/release/wasm_bindings.wasm \
  --out-dir ../apps/web/public/wasm \
  --target web \
  --typescript
```

### Run Development Server

```bash
# Navigate to Next.js app
cd apps/convert-killer

# Install dependencies
npm install

# Start dev server
npm run dev

# Open http://localhost:3000
```

---

## 📖 Usage Example

### Basic Image Conversion

```typescript
import { useConversionQueue } from "@/hooks/useConversionQueue";

function MyConverter() {
  const { jobs, addFiles, updateJobFormat, startConversion } = useConversionQueue();

  return (
    <div>
      <input
        type="file"
        accept="image/*"
        onChange={(e) => addFiles(e.target.files!)}
      />
      
      {jobs.map(job => (
        <div key={job.id}>
          <span>{job.name}</span>
          <select onChange={(e) => updateJobFormat(job.id, e.target.value)}>
            <option value="PNG">PNG</option>
            <option value="JPG">JPG</option>
            <option value="WEBP">WEBP</option>
          </select>
          <span>{job.status}</span>
        </div>
      ))}
      
      <button onClick={startConversion}>Convert</button>
    </div>
  );
}
```

### Adding a New Converter (Rust)

```rust
use converter_core::Converter;

pub struct MyConverter;

impl Converter for MyConverter {
    fn supports(&self, format: &str) -> bool {
        matches!(format.to_uppercase().as_str(), "FORMAT1" | "FORMAT2")
    }

    fn convert(&self, input: &[u8], source: &str, target: &str) -> Result<Vec<u8>, String> {
        // Your conversion logic here
        Ok(output_bytes)
    }
}
```

---

## 🏗️ Architecture

```
┌─────────────────────────────────────────────────────────────┐
│                         Browser                              │
│  ┌──────────────────────────────────────────────────────┐   │
│  │                  React UI Layer                      │   │
│  │  (Next.js + TypeScript)                             │   │
│  └──────────────────────┬───────────────────────────────┘   │
│                         │                                    │
│  ┌──────────────────────▼───────────────────────────────┐   │
│  │              useConversionQueue Hook                 │   │
│  │  • Manages job queue (max 2 concurrent)             │   │
│  │  • Handles file reading via FileReader              │   │
│  │  • ObjectURL lifecycle management                   │   │
│  └──────────────────────┬───────────────────────────────┘   │
│                         │ postMessage                        │
│  ┌──────────────────────▼───────────────────────────────┐   │
│  │               Web Worker Thread                      │   │
│  │  • Lazy loads WASM modules by category              │   │
│  │  • Caches modules for reuse                         │   │
│  │  • Handles job cancellation                         │   │
│  └──────────────────────┬───────────────────────────────┘   │
│                         │                                    │
│  ┌──────────────────────▼───────────────────────────────┐   │
│  │            WebAssembly (Rust)                        │   │
│  │  ┌────────────────────────────────────────────────┐ │   │
│  │  │ ImageConverter (image crate 0.25.9)           │ │   │
│  │  │  • PNG, JPG, WEBP, BMP, GIF, ICO, TIFF       │ │   │
│  │  └────────────────────────────────────────────────┘ │   │
│  │  ┌────────────────────────────────────────────────┐ │   │
│  │  │ AudioConverter (symphonia + hound)            │ │   │
│  │  │  • MP3, FLAC, OGG, AAC, M4A → WAV            │ │   │
│  │  └────────────────────────────────────────────────┘ │   │
│  └──────────────────────────────────────────────────────┘   │
└─────────────────────────────────────────────────────────────┘
```

### Key Design Decisions

- **Trait-based architecture**: `Converter` trait allows easy extension
- **Lazy loading**: WASM modules loaded on-demand by category
- **Zero-copy optimizations**: Direct references where possible (limited by Symphonia's `'static` requirement)
- **Correct WAV encoding**: Uses `hound` library for guaranteed header correctness
- **Next.js compatibility**: Worker uses `URL` constructor for base path support

---

## 📊 Supported Formats

### Images (7 formats)

| Format | Input | Output | Notes |
|--------|-------|--------|-------|
| PNG    | ✅    | ✅     | Transparency supported |
| JPG    | ✅    | ✅     | No transparency |
| WEBP   | ✅    | ✅     | Modern format |
| BMP    | ✅    | ✅     | Legacy format |
| GIF    | ✅    | ✅     | ⚠️ First frame only |
| ICO    | ✅    | ✅     | Windows icons |
| TIFF   | ✅    | ✅     | Professional format |

### Audio (6 → 1 format)

| Input Format | Output | Quality |
|--------------|--------|---------|
| MP3          | WAV    | PCM 16-bit |
| FLAC         | WAV    | Lossless decode |
| OGG          | WAV    | Vorbis decode |
| AAC          | WAV    | AAC decode |
| M4A          | WAV    | AAC decode |
| WAV          | WAV    | Re-encode |

**Note**: Audio always outputs to WAV (PCM 16-bit signed) due to patent licensing restrictions on MP3/AAC encoding.

---

## 🛠️ Development

### Project Structure

```
converter/
├── crates/                     # Rust workspace
│   ├── core/                   # Converter trait
│   ├── image/                  # Image converter
│   ├── audio/                  # Audio converter
│   └── wasm-bindings/          # JavaScript exports
├── apps/
│   ├── web/                    # Next.js static files
│   │   └── public/wasm/        # Compiled WASM
│   └── convert-killer/         # Main Next.js app
│       └── src/
│           ├── components/     # React components
│           ├── hooks/          # React hooks
│           ├── models/         # TypeScript types
│           ├── workers/        # Web Workers
│           └── utils/          # Utilities
└── IMPLEMENTATION_GUIDE.md     # Detailed documentation
```

### Running Tests

```bash
# Test Rust converters
cd crates/image
cargo test

cd ../audio
cargo test

# Test TypeScript (when implemented)
cd apps/convert-killer
npm test
```

### Building for Production

```bash
# 1. Build WASM (optimized)
cd crates
cargo build --target wasm32-unknown-unknown --release -p wasm-bindings
wasm-bindgen target/wasm32-unknown-unknown/release/wasm_bindings.wasm \
  --out-dir ../apps/web/public/wasm \
  --target web \
  --typescript

# 2. Build Next.js app
cd ../apps/convert-killer
npm run build

# 3. Deploy 'out/' directory to your static host
```

---

## 🤝 Contributing

We welcome contributions! Here's how you can help:

### Adding New Format Support

1. **Implement the Converter trait** in Rust:
   ```rust
   // crates/myformat/src/lib.rs
   impl Converter for MyFormatConverter {
       fn supports(&self, format: &str) -> bool { ... }
       fn convert(&self, input: &[u8], source: &str, target: &str) -> Result<Vec<u8>, String> { ... }
   }
   ```

2. **Export to WASM**:
   ```rust
   // crates/wasm-bindings/src/lib.rs
   #[wasm_bindgen]
   pub fn convert_myformat(input: &[u8], source: &str, target: &str) -> Result<Vec<u8>, JsValue> {
       // Use your converter
   }
   ```

3. **Update Worker**:
   ```typescript
   // apps/convert-killer/src/workers/converter.worker.ts
   case "myformat":
       module = { convert: (input, source, target) => wasmModule.convert_myformat(input, source, target) };
   ```

4. **Add format detection**:
   ```typescript
   const FORMAT_CATEGORIES = {
       MYEXT: "myformat",
       // ...
   };
   ```

### Code Style

- **Rust**: Follow `rustfmt` defaults
- **TypeScript**: Use Prettier with project config
- **Commits**: Use [Conventional Commits](https://www.conventionalcommits.org/)

### Pull Request Process

1. Fork the repository
2. Create a feature branch (`git checkout -b feat/amazing-feature`)
3. Commit changes (`git commit -m 'feat: add amazing feature'`)
4. Push to branch (`git push origin feat/amazing-feature`)
5. Open a Pull Request

---

## 📋 Roadmap

- [x] **Phase 1**: Image conversion (7 formats)
- [x] **Phase 2**: Audio conversion (6→1 formats)
- [x] **Phase 3**: Web Worker architecture
- [x] **Phase 4**: UX improvements
- [ ] **Phase 5**: Video conversion (FFmpeg WASM)
- [ ] **Phase 6**: Advanced features (quality slider, metadata preservation)
- [ ] **Phase 7**: Performance optimization (SIMD, multi-threading)
- [ ] **Phase 8**: i18n support (PT-BR, EN, ES)

---

## 🐛 Known Limitations

- **Animated GIFs**: Only first frame is converted (limitation of `image` crate)
- **Audio Output**: Only WAV output due to MP3/AAC patent licensing
- **Video**: Not yet implemented (requires ~30MB FFmpeg WASM)
- **Progress Reporting**: No granular progress bars (WASM limitation)

See [IMPLEMENTATION_GUIDE.md](./IMPLEMENTATION_GUIDE.md) for detailed technical documentation.

---

## 📄 License

This project is licensed under the **MIT License** - see the [LICENSE](LICENSE) file for details.

### Third-Party Licenses

- **image** crate: MIT/Apache-2.0
- **symphonia**: MPL-2.0
- **hound**: Apache-2.0
- **wasm-bindgen**: MIT/Apache-2.0
- **Next.js**: MIT

---

## 🙏 Acknowledgments

Built with:
- 🦀 **Rust** - Systems programming language
- 🕸️ **WebAssembly** - Portable binary format
- ⚛️ **Next.js** - React framework
- 📦 **wasm-bindgen** - Rust/JS interop

Inspired by the need for private, client-side file conversion tools.

---

## 📧 Contact & Support

- **Issues**: [GitHub Issues](https://github.com/arrudagba/ConvertKiller/issues)
- **Discussions**: [GitHub Discussions](https://github.com/arrudagba/ConvertKiller/discussions)
- **Documentation**: [Implementation Guide](./IMPLEMENTATION_GUIDE.md)

---

**Made with ❤️ and Rust**
