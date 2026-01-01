/* tslint:disable */
/* eslint-disable */

/**
 * Convert audio from one format to another.
 * Currently supports decoding MP3/WAV/FLAC/OGG and encoding to WAV.
 *
 * # Arguments
 * * `input` - Input audio bytes
 * * `source` - Source format (e.g., "mp3", "flac")
 * * `target` - Target format (currently only "wav" supported)
 *
 * # Returns
 * Converted audio bytes or throws JsValue error
 */
export function convert_audio(input: Uint8Array, source: string, target: string): Uint8Array;

/**
 * Convert image from one format to another.
 * Returns the converted image as a Vec<u8> (Uint8Array in JS).
 *
 * # Arguments
 * * `input` - Input image bytes
 * * `source` - Source format (e.g., "png", "jpg")
 * * `target` - Target format (e.g., "webp", "bmp")
 *
 * # Returns
 * Converted image bytes or throws JsValue error
 */
export function convert_image(input: Uint8Array, source: string, target: string): Uint8Array;

/**
 * Convert video from one format to another.
 * Currently a placeholder - requires FFmpeg WASM integration.
 *
 * # Arguments
 * * `input` - Input video bytes
 * * `source` - Source format
 * * `target` - Target format
 *
 * # Returns
 * Error indicating feature not yet implemented
 */
export function convert_video(_input: Uint8Array, source: string, target: string): Uint8Array;

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
  readonly memory: WebAssembly.Memory;
  readonly convert_audio: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number, number, number];
  readonly convert_image: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number, number, number];
  readonly convert_video: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number, number, number];
  readonly __wbindgen_externrefs: WebAssembly.Table;
  readonly __wbindgen_malloc: (a: number, b: number) => number;
  readonly __wbindgen_realloc: (a: number, b: number, c: number, d: number) => number;
  readonly __externref_table_dealloc: (a: number) => void;
  readonly __wbindgen_free: (a: number, b: number, c: number) => void;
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
export default function __wbg_init (module_or_path?: { module_or_path: InitInput | Promise<InitInput> } | InitInput | Promise<InitInput>): Promise<InitOutput>;
