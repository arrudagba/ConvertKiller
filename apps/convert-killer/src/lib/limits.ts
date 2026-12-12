/** Files above this size are rejected: input and output must fit in 4 GiB of WebAssembly memory. */
export const MAX_FILE_BYTES = 2 * 1024 ** 3;

/**
 * Files that may need a lot of memory once decoded. They run alone (never in parallel)
 * and their worker is recycled afterwards so the memory goes back to the system.
 * Audio expands ~10x when decoded to WAV, images ~4-10x when decoded to pixels.
 */
export function isHeavy(category: string | undefined, size: number): boolean {
  if (category === "audio") return size > 16 * 1024 ** 2;
  return size > 24 * 1024 ** 2;
}

/** Number of conversions that run in parallel, one Web Worker each. */
export function poolSize(): number {
  const cores = typeof navigator !== "undefined" ? navigator.hardwareConcurrency || 2 : 2;
  return Math.max(1, Math.min(4, cores - 1));
}

/** Idle workers are terminated after this delay to free their memory. */
export const WORKER_IDLE_MS = 30_000;
