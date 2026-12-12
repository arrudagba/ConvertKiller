import type { ConvertRequest, WorkerEvent } from "@/workers/protocol";
import { WORKER_IDLE_MS } from "./limits";

interface Slot {
  worker: Worker;
  jobId: string | null;
  /** Terminate the worker once its current job ends, to release WebAssembly memory. */
  recycle: boolean;
}

/**
 * A fixed-size pool of conversion workers.
 *
 * WebAssembly memory only grows, so a worker that converted a big file keeps that memory
 * until it is terminated. The pool therefore recycles workers after heavy jobs, after
 * crashes and when it has been idle for a while. Workers are created lazily.
 */
export class WorkerPool {
  private slots: Slot[] = [];
  private idleTimer: ReturnType<typeof setTimeout> | null = null;

  constructor(
    readonly size: number,
    private readonly onEvent: (event: WorkerEvent) => void,
  ) {}

  get busy(): number {
    return this.slots.filter((s) => s.jobId !== null).length;
  }

  get hasCapacity(): boolean {
    return this.busy < this.size;
  }

  /** Starts a job. Returns false when every worker is busy. */
  run(request: ConvertRequest, options: { recycle: boolean }): boolean {
    let slot = this.slots.find((s) => s.jobId === null);
    if (!slot) {
      if (this.slots.length >= this.size) return false;
      slot = this.spawn();
    }
    this.clearIdleTimer();
    slot.jobId = request.id;
    slot.recycle = options.recycle;
    slot.worker.postMessage(request);
    return true;
  }

  /** Stops a running job immediately by terminating its worker. */
  cancel(jobId: string): boolean {
    const slot = this.slots.find((s) => s.jobId === jobId);
    if (!slot) return false;
    this.kill(slot);
    this.scheduleIdle();
    return true;
  }

  dispose(): void {
    this.clearIdleTimer();
    this.slots.forEach((s) => s.worker.terminate());
    this.slots = [];
  }

  private spawn(): Slot {
    const worker = new Worker(new URL("../workers/converter.worker.ts", import.meta.url), {
      type: "module",
      name: "converter",
    });
    const slot: Slot = { worker, jobId: null, recycle: false };
    worker.onmessage = ({ data }: MessageEvent<WorkerEvent>) => this.handle(slot, data);
    worker.onerror = (event) => {
      event.preventDefault();
      if (slot.jobId) {
        this.handle(slot, {
          type: "error",
          id: slot.jobId,
          code: "INTERNAL",
          detail: event.message || "worker crashed",
          fatal: true,
        });
      }
    };
    this.slots.push(slot);
    return slot;
  }

  private handle(slot: Slot, event: WorkerEvent): void {
    if (event.id !== slot.jobId) return; // stale message from a cancelled job
    if (event.type !== "progress") {
      const fatal = event.type === "error" && event.fatal;
      if (slot.recycle || fatal) this.kill(slot);
      else slot.jobId = null;
      this.scheduleIdle();
    }
    this.onEvent(event);
  }

  private kill(slot: Slot): void {
    slot.worker.terminate();
    this.slots = this.slots.filter((s) => s !== slot);
  }

  private scheduleIdle(): void {
    if (this.busy > 0) return;
    this.clearIdleTimer();
    this.idleTimer = setTimeout(() => {
      if (this.busy === 0) this.dispose();
    }, WORKER_IDLE_MS);
  }

  private clearIdleTimer(): void {
    if (this.idleTimer) clearTimeout(this.idleTimer);
    this.idleTimer = null;
  }
}
