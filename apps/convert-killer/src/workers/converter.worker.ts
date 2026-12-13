/// <reference lib="webworker" />
// Runs one conversion at a time with the Rust engine compiled to WebAssembly, or for
// videos with the browser's WebCodecs. Cancelling means terminating this worker.
import type { EngineModule } from "@/config/formats";
import type { AacEncoderHandle, VideoEngines } from "./video";
import { isErrorCode, type ErrorCode } from "@/lib/errors";
import type { ConvertRequest, Stage, WorkerEvent } from "./protocol";

declare const self: DedicatedWorkerGlobalScope;

interface RgbaImage {
  readonly width: number;
  readonly height: number;
  takeData(): Uint8Array;
  free(): void;
}

interface Engine {
  convert(
    input: Uint8Array,
    source: string,
    target: string,
    quality: number | undefined,
    onProgress: (fraction: number) => void,
  ): Uint8Array;
  decodeRgba?(input: Uint8Array, source: string): RgbaImage;
  isAnimated?(input: Uint8Array, source: string): boolean;
  encodeGif?(width: number, height: number, frames: Uint8Array, delaysMs: Uint32Array): Uint8Array;
  addFont?(name: string, data: Uint8Array): void;
  documentFonts?(input: Uint8Array, source: string, target: string): string[];
  svgHasText?(input: Uint8Array): boolean;
  takePanic?(): string | undefined;
}

// One module per feature set; each is downloaded and compiled the first time it is needed.
// The URLs are literals so the bundler can emit the files with a content hash.
const loaders: Record<EngineModule, () => Promise<Engine>> = {
  image: async () => {
    const m = await import("../wasm/pkg/engine_image.js");
    await m.default({ module_or_path: new URL("../wasm/pkg/engine_image_bg.wasm", import.meta.url) });
    return m;
  },
  heic: async () => {
    const m = await import("../wasm/pkg/engine_heic.js");
    await m.default({ module_or_path: new URL("../wasm/pkg/engine_heic_bg.wasm", import.meta.url) });
    return m;
  },
  svg: async () => {
    const m = await import("../wasm/pkg/engine_svg.js");
    await m.default({ module_or_path: new URL("../wasm/pkg/engine_svg_bg.wasm", import.meta.url) });
    return m;
  },
  avif: async () => {
    const m = await import("../wasm/pkg/engine_avif.js");
    await m.default({ module_or_path: new URL("../wasm/pkg/engine_avif_bg.wasm", import.meta.url) });
    return m;
  },
  audio: async () => {
    const m = await import("../wasm/pkg/engine_audio.js");
    await m.default({ module_or_path: new URL("../wasm/pkg/engine_audio_bg.wasm", import.meta.url) });
    return m;
  },
  document: async () => {
    const m = await import("../wasm/pkg/engine_document.js");
    await m.default({ module_or_path: new URL("../wasm/pkg/engine_document_bg.wasm", import.meta.url) });
    return m;
  },
  async office() {
    const m = await import("../wasm/pkg/engine_office.js");
    await m.default({ module_or_path: new URL("../wasm/pkg/engine_office_bg.wasm", import.meta.url) });
    return m;
  },
};
const engines = new Map<EngineModule, Promise<Engine>>();
function loadEngine(module: EngineModule): Promise<Engine> {
  let engine = engines.get(module);
  if (!engine) {
    engine = loaders[module]();
    engines.set(module, engine);
    engine.catch(() => engines.delete(module));
  }
  return engine;
}

// Fonts for text in SVG files, served from /fonts and fetched only for the families and
// styles a document seems to use. Liberation Sans, Serif and Mono have the metrics of
// Arial, Times New Roman and Courier New.
const loadedFonts = new WeakMap<Engine, Set<string>>();
async function loadSvgFonts(engine: Engine, input: Uint8Array) {
  if (!engine.addFont || !engine.svgHasText?.(input)) return;
  const text = new TextDecoder().decode(input).toLowerCase();
  const families = ["Sans"];
  if (/serif|times|georgia|garamond|roman|cambria|palatino/.test(text.replaceAll("sans-serif", ""))) {
    families.push("Serif");
  }
  if (/mono|courier|consol|menlo|monaco|code/.test(text)) families.push("Mono");
  const bold = /bold|font-weight\s*[:=]\s*["']?\s*[6-9]00/.test(text);
  const italic = /italic|oblique/.test(text);
  const styles = [
    "Regular",
    ...(bold ? ["Bold"] : []),
    ...(italic ? ["Italic"] : []),
    ...(bold && italic ? ["BoldItalic"] : []),
  ];
  await loadFonts(
    engine,
    families.flatMap((f) => styles.map((s) => `Liberation${f}-${s}.ttf`)),
  );
}

// Fonts embedded in PDF output. The engine names the files a document draws with: the
// families of the fonts a Word or PowerPoint file uses (Carlito and Caladea stand in for
// Calibri and Cambria with the same metrics), Liberation Sans and Mono otherwise. Without
// them it falls back to the PDF standard fonts, which cover Western European text only.
async function loadPdfFonts(engine: Engine, input: Uint8Array, source: string) {
  if (!engine.addFont || !engine.documentFonts) return;
  await loadFonts(engine, engine.documentFonts(input, source, "PDF"));
}

async function loadFonts(engine: Engine, wanted: string[]) {
  const loaded = loadedFonts.get(engine) ?? new Set<string>();
  loadedFonts.set(engine, loaded);
  await Promise.all(
    wanted
      .filter((name) => !loaded.has(name))
      .map(async (name) => {
        try {
          const response = await fetch(`/fonts/${name}`);
          if (!response.ok) return;
          engine.addFont?.(name, new Uint8Array(await response.arrayBuffer()));
          loaded.add(name);
        } catch {
          // Text without its font is drawn with another one.
        }
      }),
  );
}

// The Rust WebP encoder is lossless only; browsers that can encode WebP from a canvas give
// lossy output. Safari returns PNG instead, so the result type is checked once.
let canvasWebp: Promise<boolean> | null = null;
const supportsCanvasWebp = () =>
  (canvasWebp ??= (async () => {
    try {
      if (typeof OffscreenCanvas === "undefined") return false;
      // convertToBlob throws on a canvas without a rendering context.
      const canvas = new OffscreenCanvas(1, 1);
      canvas.getContext("2d");
      const blob = await canvas.convertToBlob({ type: "image/webp", quality: 0.8 });
      return blob.type === "image/webp";
    } catch {
      return false;
    }
  })());

async function encodeLossyWebp(
  engine: Engine,
  input: Uint8Array,
  source: string,
  quality: number,
): Promise<Blob | null> {
  if (!engine.decodeRgba || !(await supportsCanvasWebp())) return null;
  const image = engine.decodeRgba(input, source);
  const { width, height } = image;
  const pixels = image.takeData();
  image.free();
  try {
    const canvas = new OffscreenCanvas(width, height);
    const context = canvas.getContext("2d");
    if (!context) return null;
    context.putImageData(
      new ImageData(
        new Uint8ClampedArray(pixels.buffer as ArrayBuffer, pixels.byteOffset, pixels.byteLength),
        width,
        height,
      ),
      0,
      0,
    );
    const blob = await canvas.convertToBlob({ type: "image/webp", quality: quality / 100 });
    return blob.type === "image/webp" ? blob : null;
  } catch {
    // Canvas size limits differ per browser; fall back to the lossless encoder.
    return null;
  }
}

// Share of the progress bar given to each stage before the engine reports its own progress.
const READ_END = 0.05;
const LOAD_END = 0.1;

const post = (event: WorkerEvent) => self.postMessage(event);

function report(id: string, stage: Stage, progress: number, cap: number) {
  post({ type: "progress", id, stage, progress, cap });
}

function classify(error: unknown): { code: ErrorCode; detail: string; fatal: boolean } {
  const message = error instanceof Error ? error.message : String(error);
  // A trap inside WebAssembly (usually allocation failure) leaves the instance unusable.
  if (error instanceof WebAssembly.RuntimeError || /unreachable|out of memory/i.test(message)) {
    return { code: "OUT_OF_MEMORY", detail: message, fatal: true };
  }
  if (error instanceof RangeError) return { code: "OUT_OF_MEMORY", detail: message, fatal: true };
  const match = message.match(/^([A-Z_]+): (.*)$/s);
  if (match && isErrorCode(match[1])) return { code: match[1], detail: match[2], fatal: false };
  return { code: "INTERNAL", detail: message, fatal: false };
}

self.onmessage = async ({ data }: MessageEvent<ConvertRequest>) => {
  const { id, file, source, target, mime, module, quality } = data;
  // Videos are read in pieces as they are converted; everything else is read whole.
  let input = new Uint8Array();
  let engine: Engine | undefined;
  try {
    report(id, "reading", 0, READ_END);
    if (module !== "video") input = new Uint8Array(await file.arrayBuffer());
  } catch (error) {
    post({ type: "error", id, code: "READ", detail: String(error), fatal: false });
    return;
  }

  try {
    report(id, "loading", READ_END, LOAD_END);
    const span = 1 - LOAD_END;
    const progressTo = (fraction: number) => {
      const progress = LOAD_END + span * fraction;
      report(id, "converting", progress, Math.min(0.99, progress + span * 0.1));
    };

    if (module === "video") {
      const { convertVideo } = await import("./video");
      const videoEngines: VideoEngines = {
        async convertAudio(wav, audioTarget, audioQuality, onProgress) {
          const audio = await loadEngine("audio");
          return audio.convert(wav, "WAV", audioTarget, audioQuality, onProgress);
        },
        async aacEncoder(sampleRate, channels, bitrate) {
          const audio = (await loadEngine("audio")) as Engine & {
            AacEncoder?: new (rate: number, channels: number, bitrate?: number) => AacEncoderHandle;
          };
          if (!audio.AacEncoder) throw new Error("ENCODE: AAC encoder missing");
          return new audio.AacEncoder(sampleRate, channels, bitrate);
        },
        async encodeGif(width, height, frames, delays) {
          const image = await loadEngine("image");
          if (!image.encodeGif) throw new Error("ENCODE: GIF encoder missing");
          return image.encodeGif(width, height, frames, delays);
        },
      };
      report(id, "converting", LOAD_END, LOAD_END + span * 0.1);
      const blob = await convertVideo(file, target, mime, quality, videoEngines, progressTo);
      post({ type: "done", id, blob });
      return;
    }

    engine = await loadEngine(module);
    if (module === "svg" || module === "avif") await loadSvgFonts(engine, input);
    if (module === "office" && target === "PDF") await loadPdfFonts(engine, input, source);
    report(id, "converting", LOAD_END, LOAD_END + span * 0.5);

    // Animations keep their frames only through the engine's (lossless) WebP encoder.
    const animated = engine.isAnimated?.(input, source) ?? false;
    if (target === "WEBP" && quality !== undefined && quality < 100 && !animated) {
      const blob = await encodeLossyWebp(engine, input, source, quality);
      if (blob) {
        post({ type: "done", id, blob });
        return;
      }
    }

    // Image conversions report decode (0.5) and encode (1.0); audio reports often.
    const output = engine.convert(input, source, target, quality, (fraction: number) => {
      const progress = LOAD_END + span * fraction;
      const cap = fraction < 0.5 ? LOAD_END + span * 0.5 : Math.min(0.99, progress + span * 0.5);
      report(id, "converting", progress, cap);
    });
    post({ type: "done", id, blob: new Blob([output as Uint8Array<ArrayBuffer>], { type: mime }) });
  } catch (error) {
    // A parser that panics on a malformed file aborts the module, like running out of
    // memory does; its message tells them apart.
    const panic = error instanceof WebAssembly.RuntimeError ? engine?.takePanic?.() : undefined;
    if (panic) {
      post({ type: "error", id, code: "DECODE", detail: panic, fatal: true });
    } else {
      post({ type: "error", id, ...classify(error) });
    }
  }
};
