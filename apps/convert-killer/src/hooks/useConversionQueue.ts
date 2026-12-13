"use client";

import { useCallback, useEffect, useLayoutEffect, useMemo, useReducer, useRef, useState } from "react";
import {
  formatById,
  formatForFile,
  extensionOf,
  outputFileName,
  runnerFor,
  targetsFor,
  type Category,
  type FormatInfo,
} from "@/config/formats";
import { describeError, type JobError } from "@/lib/errors";
import { MAX_FILE_BYTES, isHeavy, isLarge, poolSize } from "@/lib/limits";
import { sniffFile } from "@/lib/sniff";
import { canPreview, makeThumbnail } from "@/lib/thumbnail";
import { videoSupportReady } from "@/lib/videoSupport";
import { WorkerPool } from "@/lib/workerPool";
import type { Stage, WorkerEvent } from "@/workers/protocol";

export type JobStatus =
  | "unsupported" // no conversion available for this input
  | "idle" // waiting for the user to pick a target
  | "ready" // target picked, not started
  | "queued"
  | "processing"
  | "done"
  | "error"
  | "cancelled";

export interface JobResult {
  blob: Blob;
  url: string;
  name: string;
  size: number;
  elapsedMs: number;
}

export interface Job {
  id: string;
  file: File;
  name: string;
  size: number;
  /** Upper-case extension shown in the UI, even for unknown formats. */
  sourceLabel: string;
  source?: FormatInfo;
  category?: Category;
  targets: string[];
  target: string | null;
  status: JobStatus;
  stage?: Stage;
  progress: number;
  /** Where the progress is expected to stop until the next update (drives the bar animation). */
  cap: number;
  heavy: boolean;
  /** Large enough to warn that it may be slow and use a lot of memory. */
  large: boolean;
  error?: JobError;
  result?: JobResult;
  /** Thumbnail: `pending` while it is drawn, `none` when the browser can't show the file. */
  preview: "pending" | "ready" | "none";
  previewUrl?: string;
  /** Length of a video, in seconds, once its thumbnail is drawn. */
  duration?: number;
  /** The format was identified from the file content, not its extension. */
  detected: boolean;
  /** Quality used for lossy outputs, captured when the job is queued. */
  quality?: number;
}

interface State {
  jobs: Job[];
  /** Jobs of the current or last conversion run, for the overall progress. */
  batch: string[];
  announcement: string;
}

type Action =
  | { type: "add"; jobs: Job[] }
  | { type: "setTarget"; ids: string[]; target: string }
  | { type: "queue"; ids: string[]; quality: number }
  | { type: "start"; id: string }
  | { type: "progress"; id: string; stage: Stage; progress: number; cap: number }
  | { type: "done"; id: string; result: JobResult }
  | { type: "fail"; id: string; error: JobError }
  | { type: "cancel"; id: string }
  | { type: "remove"; ids: string[] }
  | { type: "preview"; id: string; url?: string; duration?: number }
  | { type: "announce"; text: string };

const ACTIVE: JobStatus[] = ["queued", "processing"];
const isActive = (job: Job) => ACTIVE.includes(job.status);
const canRetarget = (job: Job) => !isActive(job) && job.status !== "unsupported";

function update(jobs: Job[], ids: string[], fn: (job: Job) => Job): Job[] {
  const set = new Set(ids);
  return jobs.map((job) => (set.has(job.id) ? fn(job) : job));
}

function reducer(state: State, action: Action): State {
  switch (action.type) {
    case "add":
      return { ...state, jobs: [...state.jobs, ...action.jobs] };
    case "setTarget":
      return {
        ...state,
        jobs: update(state.jobs, action.ids, (job) =>
          canRetarget(job) && job.targets.includes(action.target)
            ? {
                ...job,
                target: action.target,
                status: "ready",
                progress: 0,
                cap: 0,
                error: undefined,
                result: undefined,
              }
            : job,
        ),
      };
    case "queue": {
      const running = state.jobs.some(isActive);
      return {
        ...state,
        batch: running ? [...state.batch, ...action.ids] : action.ids,
        jobs: update(state.jobs, action.ids, (job) => ({
          ...job,
          quality: action.quality,
          status: "queued",
          progress: 0,
          cap: 0,
          stage: undefined,
          error: undefined,
          result: undefined,
        })),
      };
    }
    case "start":
      return {
        ...state,
        jobs: update(state.jobs, [action.id], (job) => ({ ...job, status: "processing", stage: "reading" })),
      };
    case "progress":
      return {
        ...state,
        jobs: update(state.jobs, [action.id], (job) =>
          job.status === "processing"
            ? { ...job, stage: action.stage, progress: Math.max(job.progress, action.progress), cap: action.cap }
            : job,
        ),
      };
    case "done":
      return {
        ...state,
        jobs: update(state.jobs, [action.id], (job) => ({
          ...job,
          status: "done",
          progress: 1,
          cap: 1,
          result: action.result,
        })),
      };
    case "fail":
      return {
        ...state,
        jobs: update(state.jobs, [action.id], (job) => ({
          ...job,
          status: "error",
          progress: 0,
          cap: 0,
          error: action.error,
        })),
      };
    case "cancel":
      return {
        ...state,
        batch: state.batch.filter((id) => id !== action.id),
        jobs: update(state.jobs, [action.id], (job) =>
          job.status === "processing"
            ? { ...job, status: "cancelled", progress: 0, cap: 0, stage: undefined }
            : job.status === "queued"
              ? { ...job, status: "ready", progress: 0, cap: 0 }
              : job,
        ),
      };
    case "remove": {
      const set = new Set(action.ids);
      return {
        ...state,
        jobs: state.jobs.filter((job) => !set.has(job.id)),
        batch: state.batch.filter((id) => !set.has(id)),
      };
    }
    case "announce":
      return { ...state, announcement: action.text };
    case "preview":
      return {
        ...state,
        jobs: update(state.jobs, [action.id], (job) => ({
          ...job,
          preview: action.url ? "ready" : "none",
          previewUrl: action.url,
          duration: action.duration,
        })),
      };
  }
}

const DEFAULT_QUALITY = 85;
const QUALITY_KEY = "convertkiller:quality";

/** Builds a job; `sniffed` is the format found in the file's first bytes, if any. */
function createJob(file: File, sniffed: FormatInfo | undefined): Job {
  const byName = formatForFile(file.name);
  // The content wins over the extension: files are often misnamed or have none.
  const source = sniffed ?? byName;
  const detected = sniffed !== undefined && sniffed.id !== byName?.id;
  const ext = extensionOf(file.name);
  const targets = source ? targetsFor(source.id) : [];
  const tooLarge = file.size > MAX_FILE_BYTES;
  const base: Job = {
    id: crypto.randomUUID(),
    file,
    name: file.name,
    size: file.size,
    sourceLabel: source?.label ?? (ext ? ext.toUpperCase() : "?"),
    source,
    category: source?.category,
    targets,
    target: null,
    status: targets.length ? "idle" : "unsupported",
    progress: 0,
    cap: 0,
    heavy: isHeavy(source?.category, file.size),
    large: isLarge(source?.category, file.size),
    detected,
    preview: canPreview(source?.id, source?.category, file.size) ? "pending" : "none",
  };
  if (tooLarge) {
    return { ...base, status: "unsupported", targets: [], error: describeError("TOO_LARGE", base.sourceLabel, "") };
  }
  return base;
}

function triggerDownload(url: string, name: string) {
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  document.body.appendChild(a);
  a.click();
  a.remove();
}

function revoke(job: Job | undefined, { preview = true } = {}) {
  if (!job) return;
  if (job.result) URL.revokeObjectURL(job.result.url);
  if (preview && job.previewUrl) URL.revokeObjectURL(job.previewUrl);
}

export function useConversionQueue() {
  const [state, dispatch] = useReducer(reducer, { jobs: [], batch: [], announcement: "" });
  // Latest jobs for event handlers and callbacks, which must stay stable across renders.
  const jobsRef = useRef(state.jobs);
  /** Jobs removed so far, so thumbnails finished after their removal are freed at once. */
  const removedIds = useRef(new Set<string>());
  useLayoutEffect(() => {
    jobsRef.current = state.jobs;
  }, [state.jobs]);

  const poolRef = useRef<WorkerPool | null>(null);
  const running = useRef(new Map<string, { startedAt: number; heavy: boolean }>());

  const handleEvent = useCallback((event: WorkerEvent) => {
    const job = jobsRef.current.find((j) => j.id === event.id);
    const run = running.current.get(event.id);
    if (event.type === "progress") {
      dispatch({ type: "progress", id: event.id, stage: event.stage, progress: event.progress, cap: event.cap });
      return;
    }
    running.current.delete(event.id);
    if (!job || !job.target) return; // removed while running
    if (event.type === "done") {
      const blob = event.blob;
      const result: JobResult = {
        blob,
        url: URL.createObjectURL(blob),
        name: outputFileName(job.name, job.target),
        size: blob.size,
        elapsedMs: run ? performance.now() - run.startedAt : 0,
      };
      dispatch({ type: "done", id: job.id, result });
      dispatch({ type: "announce", text: `${job.name} converted to ${job.target}.` });
    } else {
      const error = describeError(event.code, job.sourceLabel, job.target, event.detail);
      dispatch({ type: "fail", id: job.id, error });
      dispatch({ type: "announce", text: `${job.name} failed: ${error.message}` });
    }
  }, []);

  const pool = useCallback(() => (poolRef.current ??= new WorkerPool(poolSize(), handleEvent)), [handleEvent]);

  // Scheduler: start queued jobs while there is capacity. Heavy jobs run alone.
  useEffect(() => {
    for (const job of state.jobs) {
      if (job.status !== "queued" || running.current.has(job.id) || !job.source || !job.target) continue;
      const busy = running.current.size;
      const heavyRunning = [...running.current.values()].some((r) => r.heavy);
      if (heavyRunning || (job.heavy && busy > 0) || !pool().hasCapacity) break;
      running.current.set(job.id, { startedAt: performance.now(), heavy: job.heavy });
      const target = formatById(job.target);
      pool().run(
        {
          id: job.id,
          file: job.file,
          source: job.source.id,
          target: job.target,
          mime: target?.mime ?? "application/octet-stream",
          module: runnerFor(job.source.id, job.target),
          quality: target?.lossy ? job.quality : undefined,
        },
        { recycle: job.heavy },
      );
      dispatch({ type: "start", id: job.id });
    }
  }, [state.jobs, pool]);

  // Announce the end of a run once.
  const announcedBatch = useRef<string[] | null>(null);
  useEffect(() => {
    const batch = state.jobs.filter((j) => state.batch.includes(j.id));
    if (!batch.length || batch.some(isActive) || announcedBatch.current === state.batch) return;
    announcedBatch.current = state.batch;
    const done = batch.filter((j) => j.status === "done").length;
    const failed = batch.filter((j) => j.status === "error").length;
    if (batch.length > 1) {
      dispatch({
        type: "announce",
        text: `All conversions finished: ${done} converted${failed ? `, ${failed} failed` : ""}.`,
      });
    }
  }, [state.jobs, state.batch]);

  // Warn before leaving while conversions are running.
  const active = state.jobs.some(isActive);
  useEffect(() => {
    if (!active) return;
    const onBeforeUnload = (e: BeforeUnloadEvent) => e.preventDefault();
    window.addEventListener("beforeunload", onBeforeUnload);
    return () => window.removeEventListener("beforeunload", onBeforeUnload);
  }, [active]);

  useEffect(
    () => () => {
      poolRef.current?.dispose();
      jobsRef.current.forEach((job) => revoke(job));
    },
    [],
  );

  const addFiles = useCallback(async (files: FileList | File[]) => {
    const list = Array.from(files);
    // Video targets depend on the codecs this browser can encode.
    const [sniffed] = await Promise.all([Promise.all(list.map(sniffFile)), videoSupportReady()]);
    const jobs = list.map((file, i) => createJob(file, sniffed[i]));
    if (jobs.length) dispatch({ type: "add", jobs });
    for (const job of jobs) {
      if (job.preview !== "pending" || !job.source) continue;
      void makeThumbnail(job.file, job.source.id, job.source.category).then((thumbnail) => {
        // The file may have been removed while its thumbnail was drawn.
        if (removedIds.current.has(job.id)) {
          if (thumbnail) URL.revokeObjectURL(thumbnail.url);
          return;
        }
        dispatch({ type: "preview", id: job.id, url: thumbnail?.url, duration: thumbnail?.duration });
      });
    }
  }, []);

  /** Quality of lossy outputs (1-100), remembered between visits. */
  const [quality, setQualityState] = useState(() => {
    if (typeof window === "undefined") return DEFAULT_QUALITY;
    const saved = Number(window.localStorage.getItem(QUALITY_KEY));
    return saved >= 1 && saved <= 100 ? saved : DEFAULT_QUALITY;
  });
  const qualityRef = useRef(quality);
  const setQuality = useCallback((value: number) => {
    qualityRef.current = value;
    setQualityState(value);
    window.localStorage.setItem(QUALITY_KEY, String(value));
  }, []);

  const setTarget = useCallback((id: string, target: string) => {
    revoke(
      jobsRef.current.find((j) => j.id === id),
      { preview: false },
    );
    dispatch({ type: "setTarget", ids: [id], target });
  }, []);

  /** Applies `target` to every file that supports it. Returns how many files changed. */
  const setTargetForAll = useCallback((target: string) => {
    const eligible = jobsRef.current.filter((j) => canRetarget(j) && j.targets.includes(target));
    eligible.forEach((j) => revoke(j, { preview: false }));
    dispatch({ type: "setTarget", ids: eligible.map((j) => j.id), target });
    return eligible.length;
  }, []);

  const convert = useCallback(() => {
    const ids = jobsRef.current.filter((j) => j.status === "ready").map((j) => j.id);
    if (ids.length) dispatch({ type: "queue", ids, quality: qualityRef.current });
  }, []);

  const retry = useCallback((id: string) => {
    const job = jobsRef.current.find((j) => j.id === id);
    if (job && job.target && (job.status === "error" || job.status === "cancelled"))
      dispatch({ type: "queue", ids: [id], quality: qualityRef.current });
  }, []);

  const cancel = useCallback((id: string) => {
    if (running.current.has(id)) {
      running.current.delete(id);
      poolRef.current?.cancel(id);
    }
    dispatch({ type: "cancel", id });
  }, []);

  const remove = useCallback(
    (ids: string[]) => {
      ids.forEach((id) => {
        removedIds.current.add(id);
        if (running.current.has(id)) cancel(id);
        revoke(jobsRef.current.find((j) => j.id === id));
      });
      dispatch({ type: "remove", ids });
    },
    [cancel],
  );

  const removeJob = useCallback((id: string) => remove([id]), [remove]);
  const clearCompleted = useCallback(
    () => remove(jobsRef.current.filter((j) => j.status === "done").map((j) => j.id)),
    [remove],
  );
  const clearAll = useCallback(() => remove(jobsRef.current.map((j) => j.id)), [remove]);

  const [zipping, setZipping] = useState(false);
  const downloadAll = useCallback(async () => {
    const done = jobsRef.current.filter((j) => j.status === "done" && j.result);
    if (done.length === 1) return triggerDownload(done[0].result!.url, done[0].result!.name);
    if (!done.length) return;
    setZipping(true);
    const worker = new Worker(new URL("../workers/zip.worker.ts", import.meta.url), { type: "module", name: "zip" });
    try {
      const zip = await new Promise<Uint8Array>((resolve, reject) => {
        worker.onmessage = ({ data }) => (data.ok ? resolve(data.zip) : reject(new Error(data.error)));
        worker.onerror = (e) => reject(new Error(e.message));
        worker.postMessage({ files: done.map((j) => ({ name: j.result!.name, blob: j.result!.blob })) });
      });
      const url = URL.createObjectURL(new Blob([zip as Uint8Array<ArrayBuffer>], { type: "application/zip" }));
      const stamp = new Date().toISOString().slice(0, 16).replace(/[-:T]/g, "");
      triggerDownload(url, `convertkiller-${stamp}.zip`);
      setTimeout(() => URL.revokeObjectURL(url), 60_000);
      dispatch({ type: "announce", text: `Downloading ${done.length} files as a ZIP archive.` });
    } catch (error) {
      dispatch({ type: "announce", text: `Couldn't create the ZIP archive: ${String(error)}` });
    } finally {
      worker.terminate();
      setZipping(false);
    }
  }, []);

  const stats = useMemo(() => {
    const count = (s: JobStatus) => state.jobs.filter((j) => j.status === s).length;
    const batch = state.jobs.filter((j) => state.batch.includes(j.id));
    const finished = batch.filter((j) => !isActive(j)).length;
    const progress = batch.length
      ? batch.reduce((sum, j) => sum + (isActive(j) ? (j.status === "processing" ? j.progress : 0) : 1), 0) /
        batch.length
      : 0;
    return {
      total: state.jobs.length,
      totalBytes: state.jobs.reduce((sum, j) => sum + j.size, 0),
      idle: count("idle"),
      ready: count("ready"),
      done: count("done"),
      failed: count("error"),
      active,
      batchTotal: batch.length,
      batchFinished: finished,
      batchProgress: progress,
    };
  }, [state.jobs, state.batch, active]);

  /** Targets offered by "Convert all to", with how many files each applies to. */
  const bulkTargets = useMemo(() => {
    const counts = new Map<string, number>();
    for (const job of state.jobs) {
      if (!canRetarget(job)) continue;
      for (const t of job.targets) counts.set(t, (counts.get(t) ?? 0) + 1);
    }
    return counts;
  }, [state.jobs]);

  return {
    jobs: state.jobs,
    quality,
    setQuality,
    announcement: state.announcement,
    stats,
    bulkTargets,
    zipping,
    addFiles,
    setTarget,
    setTargetForAll,
    convert,
    retry,
    cancel,
    removeJob,
    clearCompleted,
    clearAll,
    downloadAll,
  };
}
