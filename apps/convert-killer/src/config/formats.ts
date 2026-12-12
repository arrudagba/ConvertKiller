import table from "./formats.json";

export type Category = "image" | "audio";

/** WebAssembly module a conversion runs in. */
export type EngineModule = "image" | "audio" | "avif";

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
  /** Module that produces this format, when not the category's default. */
  module?: EngineModule;
}

export const FORMATS: readonly FormatInfo[] = table.formats as FormatInfo[];

const byId = new Map(FORMATS.map((f) => [f.id, f]));
const byExtension = new Map(FORMATS.flatMap((f) => f.extensions.map((ext) => [ext, f] as const)));

export const CATEGORY_LABELS: Record<Category, string> = {
  image: "Images",
  audio: "Audio",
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

/** The module that converts into `targetId`. */
export function moduleFor(targetId: string): EngineModule {
  const target = byId.get(targetId);
  return target?.module ?? target?.category ?? "image";
}

/** Lossy output formats, the ones the quality setting applies to. */
export const LOSSY_OUTPUTS = FORMATS.filter((f) => f.output && f.lossy).map((f) => f.label);

/** Formats a file of `sourceId` can be converted into (same category, never itself). */
export function targetsFor(sourceId: string): string[] {
  const source = byId.get(sourceId);
  if (!source?.input) return [];
  return FORMATS.filter((f) => f.output && f.category === source.category && f.id !== sourceId).map((f) => f.id);
}

/** Name of the converted file: keeps everything before the last dot. */
export function outputFileName(name: string, targetId: string): string {
  const target = byId.get(targetId);
  return `${baseNameOf(name)}.${target?.extensions[0] ?? targetId.toLowerCase()}`;
}

/** Value for the file input `accept` attribute. */
export const ACCEPT = FORMATS.filter((f) => f.input)
  .flatMap((f) => [`.${f.extensions.join(",.")}`, f.mime])
  .join(",");
