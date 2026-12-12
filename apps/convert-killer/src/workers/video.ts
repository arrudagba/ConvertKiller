/// <reference lib="webworker" />
// Video conversions, with the browser's own codecs (WebCodecs) and Mediabunny for reading
// and writing the containers. Tracks are copied without re-encoding whenever the output
// container can hold their codec, which is lossless and fast.
import {
  ALL_FORMATS,
  AudioSampleSink,
  BlobSource,
  BufferTarget,
  CanvasSink,
  Conversion,
  CustomAudioEncoder,
  EncodedPacket,
  Input,
  MkvOutputFormat,
  MovOutputFormat,
  Mp4OutputFormat,
  Output,
  QUALITY_HIGH,
  QUALITY_LOW,
  QUALITY_MEDIUM,
  QUALITY_VERY_HIGH,
  WebMOutputFormat,
  getFirstEncodableAudioCodec,
  getFirstEncodableVideoCodec,
  registerEncoder,
  type AudioCodec,
  type AudioSample,
  type InputAudioTrack,
  type InputVideoTrack,
  type OutputFormat,
  type Quality,
  type VideoCodec,
} from "mediabunny";

export interface VideoEngines {
  /** Encodes a WAV file into an audio format. */
  convertAudio(
    wav: Uint8Array,
    target: string,
    quality: number | undefined,
    onProgress: (f: number) => void,
  ): Promise<Uint8Array>;
  /** Encodes RGBA frames as an animated GIF. */
  encodeGif(width: number, height: number, frames: Uint8Array, delaysMs: Uint32Array): Promise<Uint8Array>;
  /** The engine's AAC encoder, for browsers without one. */
  aacEncoder(sampleRate: number, channels: number, bitrate: number | undefined): Promise<AacEncoderHandle>;
}

export interface AacEncoderHandle {
  readonly description: Uint8Array;
  readonly delay: number;
  encode(samples: Float32Array): Uint8Array[];
  flush(): Uint8Array[];
  free(): void;
}

// ---- AAC from the engine, for MP4 and MOV in browsers that can't encode it (Chrome on
// Linux, Firefox). Browsers with their own encoder (Safari, Chrome on Windows and macOS)
// keep using it: it is native code, often hardware.

const AAC_RATES = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000];
const AAC_CHANNELS = [1, 2, 3, 4, 5, 6, 8];
let engineAac: VideoEngines["aacEncoder"] | null = null;

class EngineAacEncoder extends CustomAudioEncoder {
  private encoder: AacEncoderHandle | null = null;
  private packets = 0;
  private start = 0;

  static override supports(codec: AudioCodec, config: AudioEncoderConfig): boolean {
    return (
      codec === "aac" &&
      engineAac !== null &&
      AAC_RATES.includes(config.sampleRate) &&
      AAC_CHANNELS.includes(config.numberOfChannels)
    );
  }

  async init() {
    if (!engineAac) throw new Error("no AAC encoder");
    this.encoder = await engineAac(this.config.sampleRate, this.config.numberOfChannels, this.config.bitrate);
  }

  encode(sample: AudioSample) {
    if (!this.encoder) return;
    if (this.packets === 0) this.start = sample.timestamp;
    const samples = new Float32Array(sample.numberOfFrames * sample.numberOfChannels);
    sample.copyTo(samples, { planeIndex: 0, format: "f32" });
    this.emit(this.encoder.encode(samples));
  }

  flush() {
    if (this.encoder) this.emit(this.encoder.flush());
  }

  close() {
    this.encoder?.free();
    this.encoder = null;
  }

  private emit(packets: Uint8Array[]) {
    const encoder = this.encoder;
    if (!encoder) return;
    const rate = this.config.sampleRate;
    for (const data of packets) {
      // Each frame holds 1024 samples; the first `delay` decoded ones are priming, which
      // the negative timestamp tells the muxer to cut with an edit list.
      const timestamp = this.start + (this.packets * 1024 - encoder.delay) / rate;
      const packet = new EncodedPacket(data, "key", timestamp, 1024 / rate);
      const meta =
        this.packets === 0
          ? {
              decoderConfig: {
                codec: "mp4a.40.2",
                sampleRate: rate,
                numberOfChannels: this.config.numberOfChannels,
                description: encoder.description,
              },
            }
          : undefined;
      this.onPacket(packet, meta);
      this.packets += 1;
    }
  }
}

let aacReady: Promise<void> | null = null;
function enableEngineAac(engines: VideoEngines): Promise<void> {
  engineAac = engines.aacEncoder;
  aacReady ??= (async () => {
    let native = false;
    try {
      native =
        typeof AudioEncoder !== "undefined" &&
        (await AudioEncoder.isConfigSupported({ codec: "mp4a.40.2", sampleRate: 48000, numberOfChannels: 2 }))
          .supported === true;
    } catch {
      native = false;
    }
    if (!native) registerEncoder(EngineAacEncoder);
  })();
  return aacReady;
}

class ConversionError extends Error {
  constructor(code: "UNSUPPORTED" | "DECODE" | "TOO_LARGE", detail: string) {
    // The worker reads the code from the message, as for engine errors.
    super(`${code}: ${detail}`);
  }
}

// Codecs to encode with, best first: H.264 and AAC in MP4/MOV play everywhere.
const VIDEO_CODECS: Record<string, VideoCodec[]> = {
  MP4: ["avc", "hevc", "av1", "vp9"],
  MOV: ["avc", "hevc", "av1", "vp9"],
  MKV: ["avc", "vp9", "av1", "hevc", "vp8"],
  WEBM: ["vp9", "av1", "vp8"],
};
const AUDIO_CODECS: Record<string, AudioCodec[]> = {
  MP4: ["aac", "opus", "mp3", "flac"],
  MOV: ["aac", "opus", "mp3", "flac"],
  MKV: ["opus", "aac", "vorbis", "flac", "mp3"],
  WEBM: ["opus", "vorbis"],
};
// Codecs copied as they are. MP4 and MOV can hold VP9 or Opus too, but most phones, TVs
// and editors only play H.264/HEVC with AAC/MP3 from them, which is what people convert
// to MP4 for. Matroska and WebM players handle everything those containers hold.
const COPY_VIDEO: Record<string, VideoCodec[] | "any"> = {
  MP4: ["avc", "hevc"],
  MOV: ["avc", "hevc"],
  MKV: "any",
  WEBM: "any",
};
const COPY_AUDIO: Record<string, AudioCodec[] | "any"> = {
  MP4: ["aac", "mp3"],
  MOV: ["aac", "mp3"],
  MKV: "any",
  WEBM: "any",
};

function outputFormat(target: string): OutputFormat {
  switch (target) {
    case "MP4":
      return new Mp4OutputFormat({ fastStart: "in-memory" });
    case "MOV":
      return new MovOutputFormat({ fastStart: "in-memory" });
    case "MKV":
      return new MkvOutputFormat();
    case "WEBM":
      return new WebMOutputFormat();
  }
  throw new ConversionError("UNSUPPORTED", `cannot write ${target}`);
}

function qualityPreset(quality: number | undefined): Quality {
  const q = quality ?? 85;
  if (q < 40) return QUALITY_LOW;
  if (q < 70) return QUALITY_MEDIUM;
  if (q < 95) return QUALITY_HIGH;
  return QUALITY_VERY_HIGH;
}

function openInput(file: File) {
  return new Input({ source: new BlobSource(file), formats: ALL_FORMATS });
}

async function transcode(
  file: File,
  target: string,
  mime: string,
  quality: number | undefined,
  onProgress: (f: number) => void,
): Promise<Blob> {
  const input = openInput(file);
  const format = outputFormat(target);
  const output = new Output({ format, target: new BufferTarget() });
  const preset = qualityPreset(quality);
  const videoCodecs = VIDEO_CODECS[target].filter((c) => format.getSupportedVideoCodecs().includes(c));
  const audioCodecs = AUDIO_CODECS[target].filter((c) => format.getSupportedAudioCodecs().includes(c));
  const copyVideo = (codec: VideoCodec | null) =>
    codec !== null &&
    format.getSupportedVideoCodecs().includes(codec) &&
    (COPY_VIDEO[target] === "any" || COPY_VIDEO[target].includes(codec));
  const copyAudio = (codec: AudioCodec | null) =>
    codec !== null &&
    format.getSupportedAudioCodecs().includes(codec) &&
    (COPY_AUDIO[target] === "any" || COPY_AUDIO[target].includes(codec));

  const conversion = await Conversion.init({
    input,
    output,
    tracks: "primary",
    showWarnings: false,
    // Copied tracks may start a few milliseconds off zero (AAC priming); shifting the
    // whole timeline keeps every track in sync and allows the copy.
    copy: { shiftTolerance: Infinity },
    // Copy tracks the output can hold; otherwise re-encode with the first codec this
    // browser can encode.
    video: async (track: InputVideoTrack) => {
      if (copyVideo(track.codec)) return {};
      const codec = await getFirstEncodableVideoCodec(videoCodecs, {
        width: track.displayWidth,
        height: track.displayHeight,
      });
      return codec ? { codec, bitrate: preset } : { discard: true };
    },
    audio: async (track: InputAudioTrack) => {
      if (copyAudio(track.codec)) return {};
      const codec = await getFirstEncodableAudioCodec(audioCodecs, {
        numberOfChannels: track.numberOfChannels,
        sampleRate: track.sampleRate,
      });
      return codec ? { codec, bitrate: preset } : { discard: true };
    },
  });

  const lost = conversion.discardedTracks.filter((d) => d.reason !== "discarded_by_user");
  const noEncoder = conversion.discardedTracks.find((d) => d.reason === "discarded_by_user");
  if (!conversion.isValid || noEncoder) {
    const what = (noEncoder ?? lost[0])?.track.type ?? "video";
    throw new ConversionError(
      "UNSUPPORTED",
      noEncoder
        ? `this browser can't encode ${what} for ${target}`
        : `this browser can't read the ${what} of this file (${lost[0]?.reason ?? "no tracks"})`,
    );
  }
  conversion.onProgress = (progress) => onProgress(progress);
  await conversion.execute();
  const buffer = output.target.buffer;
  if (!buffer) throw new Error("no output");
  return new Blob([buffer], { type: mime });
}

/** WAV with 16-bit samples: lossy audio in videos carries no more precision than that. */
function wavHeader(channels: number, sampleRate: number, dataBytes: number): Uint8Array {
  const header = new DataView(new ArrayBuffer(44));
  const text = (at: number, s: string) => [...s].forEach((c, i) => header.setUint8(at + i, c.charCodeAt(0)));
  text(0, "RIFF");
  header.setUint32(4, 36 + dataBytes, true);
  text(8, "WAVE");
  text(12, "fmt ");
  header.setUint32(16, 16, true);
  header.setUint16(20, 1, true);
  header.setUint16(22, channels, true);
  header.setUint32(24, sampleRate, true);
  header.setUint32(28, sampleRate * channels * 2, true);
  header.setUint16(32, channels * 2, true);
  header.setUint16(34, 16, true);
  text(36, "data");
  header.setUint32(40, dataBytes, true);
  return new Uint8Array(header.buffer);
}

/** Largest decoded audio track, in bytes of 16-bit PCM (about 3 hours of stereo at 48 kHz). */
const MAX_PCM_BYTES = 2 * 1024 ** 3 - 64;

async function decodeAudio(file: File, onProgress: (f: number) => void): Promise<Uint8Array> {
  const input = openInput(file);
  const track = await input.getPrimaryAudioTrack();
  if (!track) throw new ConversionError("DECODE", "the file has no audio track");
  if (!(await track.canDecode())) {
    throw new ConversionError("UNSUPPORTED", `this browser can't decode ${track.codec ?? "this"} audio`);
  }
  const channels = track.numberOfChannels;
  const rate = track.sampleRate;
  const duration = await track.computeDuration();
  if (duration * rate * channels * 2 > MAX_PCM_BYTES) {
    throw new ConversionError("TOO_LARGE", "the audio track is too long to convert in the browser");
  }
  const chunks: Int16Array[] = [];
  let bytes = 0;
  const sink = new AudioSampleSink(track);
  for await (const sample of sink.samples()) {
    const floats = new Float32Array(sample.numberOfFrames * channels);
    sample.copyTo(floats, { planeIndex: 0, format: "f32" });
    const ints = new Int16Array(floats.length);
    for (let i = 0; i < floats.length; i++) {
      const s = Math.round(floats[i] * 32768);
      ints[i] = s > 32767 ? 32767 : s < -32768 ? -32768 : s;
    }
    chunks.push(ints);
    bytes += ints.byteLength;
    if (bytes > MAX_PCM_BYTES) throw new ConversionError("TOO_LARGE", "the audio track is too long");
    if (duration > 0) onProgress(Math.min(1, sample.timestamp / duration));
    sample.close();
  }
  if (bytes === 0) throw new ConversionError("DECODE", "the audio track is empty");
  const wav = new Uint8Array(44 + bytes);
  wav.set(wavHeader(channels, rate, bytes));
  let at = 44;
  for (const chunk of chunks) {
    wav.set(new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength), at);
    at += chunk.byteLength;
  }
  return wav;
}

/** Frame rate, width and length limit of GIFs made from videos. */
const GIF_FPS = 10;
const GIF_MAX_WIDTH = 480;
const GIF_MAX_SECONDS = 60;

async function toGif(file: File, engines: VideoEngines, onProgress: (f: number) => void): Promise<Uint8Array> {
  const input = openInput(file);
  const track = await input.getPrimaryVideoTrack();
  if (!track) throw new ConversionError("DECODE", "the file has no video track");
  if (!(await track.canDecode())) {
    throw new ConversionError("UNSUPPORTED", `this browser can't decode ${track.codec ?? "this"} video`);
  }
  const start = await track.getFirstTimestamp();
  const duration = (await track.computeDuration()) - start;
  if (duration > GIF_MAX_SECONDS) {
    throw new ConversionError("TOO_LARGE", `GIFs are limited to ${GIF_MAX_SECONDS} seconds of video`);
  }
  const width = Math.min(GIF_MAX_WIDTH, track.displayWidth);
  const height = Math.max(1, Math.round((width * track.displayHeight) / track.displayWidth));
  const count = Math.max(1, Math.floor(duration * GIF_FPS));
  const timestamps = Array.from({ length: count }, (_, i) => start + i / GIF_FPS);

  const frameBytes = width * height * 4;
  const frames = new Uint8Array(frameBytes * count);
  const canvas = new OffscreenCanvas(width, height);
  const context = canvas.getContext("2d", { willReadFrequently: true });
  if (!context) throw new Error("no 2D canvas");
  const sink = new CanvasSink(track, { width, height, fit: "contain" });
  let index = 0;
  for await (const wrapped of sink.canvasesAtTimestamps(timestamps)) {
    if (wrapped) {
      context.clearRect(0, 0, width, height);
      context.drawImage(wrapped.canvas, 0, 0);
    }
    // A missing frame repeats the previous one.
    frames.set(context.getImageData(0, 0, width, height).data, index * frameBytes);
    index += 1;
    onProgress(index / count);
  }
  const delays = new Uint32Array(count).fill(1000 / GIF_FPS);
  return engines.encodeGif(width, height, frames, delays);
}

export async function convertVideo(
  file: File,
  target: string,
  mime: string,
  quality: number | undefined,
  engines: VideoEngines,
  onProgress: (fraction: number) => void,
): Promise<Blob> {
  if (target in VIDEO_CODECS) {
    await enableEngineAac(engines);
    return transcode(file, target, mime, quality, onProgress);
  }
  if (target === "GIF") {
    const gif = await toGif(file, engines, (f) => onProgress(f * 0.7));
    return new Blob([gif as Uint8Array<ArrayBuffer>], { type: mime });
  }
  // Audio: decode the track here, then encode it with the audio engine.
  const wav = await decodeAudio(file, (f) => onProgress(f * 0.5));
  if (target === "WAV") return new Blob([wav as Uint8Array<ArrayBuffer>], { type: mime });
  const out = await engines.convertAudio(wav, target, quality, (f) => onProgress(0.5 + f * 0.5));
  return new Blob([out as Uint8Array<ArrayBuffer>], { type: mime });
}
