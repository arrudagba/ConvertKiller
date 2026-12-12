import type { EngineModule } from "@/config/formats";
import type { ErrorCode } from "@/lib/errors";

export type Stage = "reading" | "loading" | "converting";

export interface ConvertRequest {
  id: string;
  file: File;
  source: string;
  target: string;
  /** MIME type of the output, used to build the result Blob inside the worker. */
  mime: string;
  /** WebAssembly module that performs the conversion. */
  module: EngineModule;
  /** 1-100, for lossy outputs. */
  quality?: number;
}

export type WorkerEvent =
  /** `progress` is the overall fraction; `cap` is where it is expected to stop until the next update. */
  | { type: "progress"; id: string; stage: Stage; progress: number; cap: number }
  /** The Blob is built in the worker so the main thread never copies the bytes. */
  | { type: "done"; id: string; blob: Blob }
  | { type: "error"; id: string; code: ErrorCode; detail: string; fatal: boolean };
