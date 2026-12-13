/* tslint:disable */
/* eslint-disable */

/**
 * Registers a font, named like `LiberationSans-BoldItalic.ttf`: for text in SVG files,
 * and for PDF output.
 */
export function addFont(name: string, data: Uint8Array | number[]): void;

/**
 * Converts `input` from `source` to `target` (format ids or file extensions).
 *
 * `quality` (1 to 100) applies to lossy outputs; `on_progress`, when given, is called with
 * a number between 0 and 1.
 */
export function convert(input: Uint8Array | number[], source: string, target: string, quality?: number | null, on_progress?: Function | null): Uint8Array;

/**
 * The font files a document conversion draws with (Word and PowerPoint files are scanned
 * for the fonts they name), for the caller to fetch and register with `addFont`.
 */
export function documentFonts(input: Uint8Array | number[], source: string, target: string): string[];

/**
 * Keeps the message of a panic. The module aborts on a panic, which the worker sees as a
 * trap; the message tells a file a parser choked on from memory running out.
 */
export function start(): void;

/**
 * Whether `source` can be converted into `target`.
 */
export function supports(source: string, target: string): boolean;

/**
 * The message of the panic that stopped the last call, if one did.
 */
export function takePanic(): string | undefined;

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
    readonly memory: WebAssembly.Memory;
    readonly addFont: (a: number, b: number, c: number, d: number) => void;
    readonly convert: (a: number, b: number, c: number, d: number, e: number, f: number, g: number, h: number) => [number, number, number, number];
    readonly documentFonts: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number];
    readonly start: () => void;
    readonly supports: (a: number, b: number, c: number, d: number) => number;
    readonly takePanic: () => [number, number];
    readonly __wbindgen_exn_store: (a: number) => void;
    readonly __externref_table_alloc: () => number;
    readonly __wbindgen_externrefs: WebAssembly.Table;
    readonly __wbindgen_malloc: (a: number, b: number) => number;
    readonly __wbindgen_realloc: (a: number, b: number, c: number, d: number) => number;
    readonly __wbindgen_free: (a: number, b: number, c: number) => void;
    readonly __externref_table_dealloc: (a: number) => void;
    readonly __externref_drop_slice: (a: number, b: number) => void;
    readonly __wbindgen_start: () => void;
}

export type SyncInitInput = BufferSource | WebAssembly.Module;

/**
 * Instantiates the given `module`, which can either be bytes or
 * a precompiled `WebAssembly.Module`.
 *
 * @param {{ module: SyncInitInput }} module - Passing `SyncInitInput` directly is deprecated.
 *
 * @returns {InitOutput}
 */
export function initSync(module: { module: SyncInitInput } | SyncInitInput): InitOutput;

/**
 * If `module_or_path` is {RequestInfo} or {URL}, makes a request and
 * for everything else, calls `WebAssembly.instantiate` directly.
 *
 * @param {{ module_or_path: InitInput | Promise<InitInput> }} module_or_path - Passing `InitInput` directly is deprecated.
 *
 * @returns {Promise<InitOutput>}
 */
export default function __wbg_init (module_or_path: { module_or_path: InitInput | Promise<InitInput> } | InitInput | Promise<InitInput>): Promise<InitOutput>;
