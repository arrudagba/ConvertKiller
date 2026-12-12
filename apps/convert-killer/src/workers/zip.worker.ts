/// <reference lib="webworker" />
// Packs converted files into a ZIP off the main thread. Files are stored, not deflated:
// most outputs are already compressed and storing is an order of magnitude faster.
import { zipSync, type Zippable } from "fflate";

declare const self: DedicatedWorkerGlobalScope;

export interface ZipRequest {
  files: { name: string; blob: Blob }[];
}

self.onmessage = async ({ data }: MessageEvent<ZipRequest>) => {
  try {
    const entries: Zippable = {};
    const used = new Set<string>();
    for (const { name, blob } of data.files) {
      entries[uniqueName(name, used)] = [new Uint8Array(await blob.arrayBuffer()), { level: 0 }];
    }
    const zip = zipSync(entries);
    self.postMessage({ ok: true, zip }, [zip.buffer]);
  } catch (error) {
    self.postMessage({ ok: false, error: String(error) });
  }
};

function uniqueName(name: string, used: Set<string>): string {
  let candidate = name;
  const dot = name.lastIndexOf(".");
  for (let n = 2; used.has(candidate); n++) {
    candidate = dot > 0 ? `${name.slice(0, dot)} (${n})${name.slice(dot)}` : `${name} (${n})`;
  }
  used.add(candidate);
  return candidate;
}
