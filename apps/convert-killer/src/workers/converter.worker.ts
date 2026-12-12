/// <reference lib="webworker" />
// Runs one conversion at a time with the Rust engine compiled to WebAssembly.
// The engine call is synchronous, so cancelling means terminating this worker.
import init, { convert } from "../wasm/pkg/wasm_bindings.js";
import { isErrorCode, type ErrorCode } from "@/lib/errors";
import type { ConvertRequest, Stage, WorkerEvent } from "./protocol";

declare const self: DedicatedWorkerGlobalScope;

let engine: Promise<unknown> | null = null;
const loadEngine = () =>
  (engine ??= init({ module_or_path: new URL("../wasm/pkg/wasm_bindings_bg.wasm", import.meta.url) }));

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
  const { id, file, source, target, mime } = data;
  let input: Uint8Array;
  try {
    report(id, "reading", 0, READ_END);
    input = new Uint8Array(await file.arrayBuffer());
  } catch (error) {
    post({ type: "error", id, code: "READ", detail: String(error), fatal: false });
    return;
  }

  try {
    report(id, "loading", READ_END, LOAD_END);
    await loadEngine();

    // Image conversions report decode (0.5) and encode (1.0); audio reports often.
    const span = 1 - LOAD_END;
    report(id, "converting", LOAD_END, LOAD_END + span * 0.5);
    const output = convert(input, source, target, (fraction: number) => {
      const progress = LOAD_END + span * fraction;
      const cap = fraction < 0.5 ? LOAD_END + span * 0.5 : Math.min(0.99, progress + span * 0.5);
      report(id, "converting", progress, cap);
    });
    post({ type: "done", id, blob: new Blob([output as Uint8Array<ArrayBuffer>], { type: mime }) });
  } catch (error) {
    post({ type: "error", id, ...classify(error) });
  }
};
