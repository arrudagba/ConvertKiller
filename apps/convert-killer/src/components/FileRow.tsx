"use client";

import {
  ArrowClockwise,
  ArrowRight,
  CaretDown,
  CheckCircle,
  CircleNotch,
  Clock,
  DownloadSimple,
  File as FileIcon,
  FileAudio,
  FileCode,
  FileImage,
  FileText,
  FileVideo,
  Play,
  Prohibit,
  StopCircle,
  Warning,
  WarningCircle,
  X,
  type Icon,
} from "@phosphor-icons/react";
import { memo, useState } from "react";
import { formatById, type Category } from "@/config/formats";
import type { Job, JobStatus } from "@/hooks/useConversionQueue";
import { useCreepingProgress } from "@/hooks/useCreepingProgress";
import { formatBytes, formatDuration, formatSizeDelta } from "@/lib/format";

const CATEGORY_ICONS: Record<Category, Icon> = {
  image: FileImage,
  audio: FileAudio,
  video: FileVideo,
  document: FileText,
  data: FileCode,
};

interface FileRowProps {
  job: Job;
  onPickTarget: (anchor: HTMLElement, job: Job) => void;
  onRetry: (id: string) => void;
  onCancel: (id: string) => void;
  onRemove: (id: string) => void;
  onPreview: (job: Job) => void;
}

const STAGE_LABELS = { reading: "Reading file", loading: "Loading converter", converting: "Converting" } as const;

const BADGES: Partial<Record<JobStatus, { icon: Icon; label: string; className: string; spin?: boolean }>> = {
  ready: { icon: Clock, label: "Ready", className: "bg-gray-600 text-gray-100" },
  queued: { icon: Clock, label: "Queued", className: "bg-gray-600 text-gray-100" },
  processing: { icon: CircleNotch, label: "Converting", className: "bg-blue-700 text-white", spin: true },
  done: { icon: CheckCircle, label: "Done", className: "bg-green-700 text-white" },
  error: { icon: WarningCircle, label: "Failed", className: "bg-red-700 text-white" },
  cancelled: { icon: Prohibit, label: "Cancelled", className: "bg-gray-600 text-gray-100" },
  unsupported: { icon: Prohibit, label: "Unsupported", className: "bg-gray-700 text-gray-200" },
};

const iconButton =
  "inline-flex h-8 w-8 items-center justify-center rounded text-gray-400 transition-colors hover:bg-white/10 hover:text-white disabled:pointer-events-none disabled:opacity-40";

/** Video length as m:ss, or h:mm:ss. */
function clock(seconds: number): string {
  const total = Math.round(seconds);
  const [h, m, s] = [Math.floor(total / 3600), Math.floor((total % 3600) / 60), total % 60];
  const pad = (n: number) => String(n).padStart(2, "0");
  return h ? `${h}:${pad(m)}:${pad(s)}` : `${m}:${pad(s)}`;
}

function Thumbnail({ job, onPreview }: { job: Job; onPreview: (job: Job) => void }) {
  const [failed, setFailed] = useState(false);
  const FallbackIcon = job.category ? CATEGORY_ICONS[job.category] : FileIcon;
  const box =
    "relative flex h-10 w-10 shrink-0 items-center justify-center overflow-hidden rounded bg-gray-700 text-gray-300";
  if (!job.previewUrl || failed) {
    return (
      <div className={box}>
        <FallbackIcon size={22} aria-hidden className={job.preview === "pending" ? "animate-pulse" : undefined} />
      </div>
    );
  }
  const video = job.category === "video";
  return (
    <button
      type="button"
      onClick={() => onPreview(job)}
      aria-label={video ? `Play ${job.name}` : `View ${job.name}`}
      title={video ? "Play video" : "View image"}
      className={`${box} group outline-none focus-visible:ring-2 focus-visible:ring-blue-400 ${video ? "cursor-pointer" : "cursor-zoom-in"}`}
    >
      {/* eslint-disable-next-line @next/next/no-img-element -- local blob URL, nothing to optimize */}
      <img
        src={job.previewUrl}
        alt=""
        decoding="async"
        className="h-full w-full object-cover"
        onError={() => setFailed(true)}
      />
      {video && (
        <>
          <span className="absolute inset-0 flex items-center justify-center bg-black/30 transition-colors group-hover:bg-black/10">
            <Play size={16} weight="fill" className="text-white drop-shadow" aria-hidden />
          </span>
          {job.duration !== undefined && (
            <span className="absolute right-0 bottom-0 rounded-tl bg-black/70 px-0.5 text-[9px] leading-tight text-white">
              {clock(job.duration)}
            </span>
          )}
        </>
      )}
    </button>
  );
}

function ProgressBar({ job }: { job: Job }) {
  const active = job.status === "processing";
  const value = useCreepingProgress(job.progress, job.cap, active);
  if (job.status !== "processing" && job.status !== "done") return null;
  const pct = Math.round(value * 100);
  return (
    <div
      role="progressbar"
      aria-label={`Converting ${job.name}`}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={pct}
      className="absolute inset-x-0 bottom-0 h-1 bg-white/5"
    >
      <div
        className={`h-full transition-[width,background-color,opacity] duration-300 ease-out ${
          active ? "bg-blue-500" : "animate-fade-out bg-green-500"
        }`}
        style={{ width: `${pct}%` }}
      />
    </div>
  );
}

function Details({ job }: { job: Job }) {
  const base = "text-xs text-gray-400";
  switch (job.status) {
    case "unsupported":
      return (
        <p className={base}>
          {job.error?.message ??
            (job.source
              ? `${job.sourceLabel} files can't be converted to other formats yet.`
              : job.sourceLabel === "?"
                ? "This file has no extension, so its type is unknown."
                : `${job.sourceLabel} files aren't supported yet.`)}
        </p>
      );
    case "idle":
    case "ready": {
      const hint = job.status === "idle" ? "Choose an output format" : "Ready to convert";
      return (
        <p className={base}>
          {formatBytes(job.size)} · {hint}
          {job.detected && <span className="text-gray-300"> · Detected as {job.sourceLabel}</span>}
        </p>
      );
    }
    case "queued":
      return <p className={base}>{formatBytes(job.size)} · Waiting for a free slot</p>;
    case "processing":
      return (
        <p className={base}>
          {formatBytes(job.size)} · {STAGE_LABELS[job.stage ?? "reading"]}… {Math.round(job.progress * 100)}%
        </p>
      );
    case "cancelled":
      return <p className={base}>{formatBytes(job.size)} · Cancelled</p>;
    case "done": {
      const r = job.result!;
      const delta = formatSizeDelta(job.size, r.size);
      const smaller = r.size < job.size;
      return (
        <p className={base}>
          {formatBytes(job.size)} → <span className="text-gray-200">{formatBytes(r.size)}</span>{" "}
          <span className={smaller ? "text-green-400" : "text-amber-300"}>({delta})</span> ·{" "}
          {formatDuration(r.elapsedMs)}
        </p>
      );
    }
    case "error":
      return (
        <div className="text-xs">
          <p className="text-red-300">{job.error?.message}</p>
          {job.error?.detail && (
            <details className="mt-0.5 text-gray-400">
              <summary className="cursor-pointer select-none hover:text-gray-200">Details</summary>
              <p className="mt-1 break-words">{job.error.detail}</p>
            </details>
          )}
        </div>
      );
  }
}

function FileRowImpl({ job, onPickTarget, onRetry, onCancel, onRemove, onPreview }: FileRowProps) {
  const badge = BADGES[job.status];
  const busy = job.status === "processing" || job.status === "queued";
  const canPick = !busy && job.status !== "unsupported";
  const target = job.target ? formatById(job.target)?.label : null;

  return (
    <li className="relative animate-row-in overflow-hidden rounded-md bg-[#2A2A32] text-sm text-white">
      <div className="flex flex-col gap-3 px-4 py-3 sm:flex-row sm:items-center sm:gap-4">
        <div className="flex min-w-0 flex-1 items-center gap-3">
          <Thumbnail job={job} onPreview={onPreview} />
          <div className="min-w-0 flex-1">
            <p className="truncate" title={job.name}>
              {job.name}
            </p>
            <Details job={job} />
            {job.large && (job.status === "idle" || job.status === "ready") && (
              <p className="mt-0.5 flex items-center gap-1 text-xs text-amber-300">
                <Warning size={12} aria-hidden /> Large file: may take a while and use a lot of memory
              </p>
            )}
          </div>
        </div>

        <div className="flex items-center justify-between gap-2 sm:justify-end">
          <div className="flex items-center gap-2 text-gray-200">
            <span className="rounded bg-gray-700 px-2 py-1 text-xs">{job.sourceLabel}</span>
            {job.status !== "unsupported" && (
              <>
                <ArrowRight size={14} className="opacity-70" aria-hidden />
                <button
                  type="button"
                  onClick={(e) => onPickTarget(e.currentTarget, job)}
                  disabled={!canPick}
                  aria-haspopup="dialog"
                  aria-label={`Output format for ${job.name}: ${target ?? "not selected"}`}
                  className={`flex min-w-20 items-center justify-between gap-1.5 rounded px-3 py-1 text-xs transition-colors ${
                    !canPick
                      ? "cursor-not-allowed bg-gray-800 text-gray-400"
                      : target
                        ? "bg-gray-700 text-white hover:bg-gray-600"
                        : "bg-gray-600 text-white ring-1 ring-gray-400/60 hover:bg-gray-500"
                  }`}
                >
                  <span>{target ?? "Choose"}</span>
                  <CaretDown size={12} aria-hidden />
                </button>
              </>
            )}
          </div>

          <div className="flex items-center gap-1">
            {badge && (
              <span
                className={`mr-1 flex items-center gap-1.5 rounded-full px-2.5 py-1 text-xs font-medium ${badge.className}`}
              >
                <badge.icon size={14} weight="bold" className={badge.spin ? "animate-spin" : ""} aria-hidden />
                {job.status === "processing" ? `${Math.round(job.progress * 100)}%` : badge.label}
              </span>
            )}

            {job.status === "done" && job.result && (
              <a
                href={job.result.url}
                download={job.result.name}
                className="flex items-center gap-1.5 rounded bg-green-700 px-3 py-1.5 text-xs font-medium text-white transition-colors hover:bg-green-600"
              >
                <DownloadSimple size={14} weight="bold" aria-hidden />
                Download
              </a>
            )}
            {(job.status === "error" || job.status === "cancelled") && (
              <button
                type="button"
                onClick={() => onRetry(job.id)}
                className={iconButton}
                aria-label={`Retry ${job.name}`}
                title="Retry"
              >
                <ArrowClockwise size={18} />
              </button>
            )}
            {busy ? (
              <button
                type="button"
                onClick={() => onCancel(job.id)}
                className={iconButton}
                aria-label={`Cancel ${job.name}`}
                title="Cancel"
              >
                <StopCircle size={20} />
              </button>
            ) : (
              <button
                type="button"
                onClick={() => onRemove(job.id)}
                className={iconButton}
                aria-label={`Remove ${job.name}`}
                title="Remove"
              >
                <X size={18} />
              </button>
            )}
          </div>
        </div>
      </div>
      <ProgressBar job={job} />
    </li>
  );
}

export const FileRow = memo(FileRowImpl);
