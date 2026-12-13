import table from "./formats.json";

export type Category = "image" | "audio" | "video" | "document" | "data";

/** WebAssembly module a conversion runs in. */
export type EngineModule = "image" | "heic" | "svg" | "avif" | "audio" | "document" | "office";

/** Where a conversion runs: an engine module, or the browser's WebCodecs pipeline. */
export type Runner = EngineModule | "video";

export interface FormatInfo {
  id: string;
  label: string;
  category: Category;
  mime: string;
  extensions: string[];
  input: boolean;
  output: boolean;
  /** Whether the output quality setting applies. */
  lossy: boolean;
  /** What produces this format, when not the category's default module. */
  module?: Runner;
  /** Module needed to read this format, when not the category's default module. */
  inputModule?: EngineModule;
  /** Formats of other categories this one converts into (a CSV table into documents). */
  alsoTo?: string[];
}

export const FORMATS: readonly FormatInfo[] = table.formats as FormatInfo[];

const byId = new Map(FORMATS.map((f) => [f.id, f]));
const byExtension = new Map(FORMATS.flatMap((f) => f.extensions.map((ext) => [ext, f] as const)));

export const CATEGORY_LABELS: Record<Category, string> = {
  image: "Images",
  audio: "Audio",
  video: "Video",
  document: "Documents",
  data: "Data",
};

const DEFAULT_MODULE: Record<Category, Runner> = {
  image: "image",
  audio: "audio",
  video: "video",
  document: "document",
  data: "document",
};

/** Extension of a file name, lower-case and without the dot ("" when there is none). */
export function extensionOf(name: string): string {
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(dot + 1).toLowerCase() : "";
}

/** File name without its last extension. */
export function baseNameOf(name: string): string {
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(0, dot) : name;
}

export function formatById(id: string): FormatInfo | undefined {
  return byId.get(id);
}

/** Input format of a file, from its extension. */
export function formatForFile(name: string): FormatInfo | undefined {
  const format = byExtension.get(extensionOf(name));
  return format?.input ? format : undefined;
}

/** What converts `sourceId` into `targetId`. */
export function runnerFor(sourceId: string, targetId: string): Runner {
  const source = byId.get(sourceId);
  const target = byId.get(targetId);
  if (source?.category === "video") return "video";
  // The AVIF module has every image decoder, so it takes HEIC and SVG too.
  if (target?.module) return target.module;
  if (source?.inputModule) return source.inputModule;
  return DEFAULT_MODULE[target?.category ?? "image"];
}

/** Lossy output formats, the ones the quality setting applies to. */
export const LOSSY_OUTPUTS = FORMATS.filter((f) => f.output && f.lossy).map((f) => f.label);

/** Video outputs the browser can encode; all of them until checked. */
let videoOutputs: ReadonlySet<string> | null = null;

export function setVideoOutputs(ids: Iterable<string>) {
  videoOutputs = new Set(ids);
}

/**
 * Formats a file of `sourceId` can be converted into (never itself): the same category,
 * the formats it lists in `alsoTo`, and for videos also their audio track and an animated
 * GIF.
 */
export function targetsFor(sourceId: string): string[] {
  const source = byId.get(sourceId);
  if (!source?.input) return [];
  const sameCategory = (f: FormatInfo) =>
    f.category === source.category && (f.category !== "video" || !videoOutputs || videoOutputs.has(f.id));
  const fromVideo = (f: FormatInfo) => source.category === "video" && (f.category === "audio" || f.id === "GIF");
  const listed = (f: FormatInfo) => source.alsoTo?.includes(f.id) ?? false;
  // The source's own category first: a video is mostly converted to another video.
  return FORMATS.filter((f) => f.output && f.id !== sourceId && (sameCategory(f) || fromVideo(f) || listed(f)))
    .sort((a, b) => Number(b.category === source.category) - Number(a.category === source.category))
    .map((f) => f.id);
}

/** Name of the converted file: keeps everything before the last dot. */
export function outputFileName(name: string, targetId: string): string {
  const target = byId.get(targetId);
  return `${baseNameOf(name)}.${target?.extensions[0] ?? targetId.toLowerCase()}`;
}

/** Value for the file input `accept` attribute. */
export const ACCEPT = FORMATS.filter((f) => f.input)
  .flatMap((f) => [`.${f.extensions.join(",.")}`, f.mime.split(";")[0]])
  .join(",");
