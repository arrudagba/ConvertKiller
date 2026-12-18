"use client";

import { Broom, CaretDown, Trash } from "@phosphor-icons/react";
import { useCallback, useState } from "react";
import { formatById, LOSSY_OUTPUTS } from "@/config/formats";
import type { Job, useConversionQueue } from "@/hooks/useConversionQueue";
import { formatBytes, pluralize } from "@/lib/format";
import { ConvertButton } from "./ConvertButton";
import { FileRow } from "./FileRow";
import { FormatPicker, type PickerOption } from "./FormatPicker";
import { PreviewDialog } from "./PreviewDialog";

type Queue = ReturnType<typeof useConversionQueue>;

type Picker = { anchor: HTMLElement; job: Job } | { anchor: HTMLElement; job: null };

const secondaryButton =
  "flex items-center gap-1.5 rounded px-3 py-1.5 text-xs text-gray-300 transition-colors hover:bg-white/10 hover:text-white disabled:pointer-events-none disabled:opacity-40";

export function FileList({ queue }: { queue: Queue }) {
  const { jobs, stats, bulkTargets, zipping } = queue;
  const showQuality = jobs.some((j) => j.target && formatById(j.target)?.lossy);
  const [picker, setPicker] = useState<Picker | null>(null);
  const [bulkChoice, setBulkChoice] = useState<string | null>(null);
  const [bulkNote, setBulkNote] = useState("");
  const [preview, setPreview] = useState<Job | null>(null);
  const openPreview = useCallback((job: Job) => setPreview(job), []);

  const openRowPicker = useCallback((anchor: HTMLElement, job: Job) => setPicker({ anchor, job }), []);
  const closePicker = () => setPicker(null);

  const eligible = jobs.filter(
    (j) => j.status !== "unsupported" && j.status !== "queued" && j.status !== "processing",
  ).length;
  const bulkOptions: PickerOption[] = [...bulkTargets.entries()].map(([id, count]) => ({
    id,
    hint: count < eligible ? `${count} of ${eligible} files` : undefined,
  }));

  const selectFormat = (id: string) => {
    if (!picker) return;
    if (picker.job) {
      queue.setTarget(picker.job.id, id);
    } else {
      const applied = queue.setTargetForAll(id);
      setBulkChoice(id);
      setBulkNote(applied < stats.total ? `Applied to ${applied} of ${pluralize(stats.total, "file")}` : "");
    }
    closePicker();
  };

  const converting = stats.active;
  const label = stats.idle > 0 ? "Choose a format to convert" : "Nothing left to convert";

  return (
    <section aria-label="Files" className="mt-8">
      <div className="mb-3 flex flex-wrap items-center justify-between gap-2 text-xs text-gray-400">
        <p>
          {pluralize(stats.total, "file")} · {formatBytes(stats.totalBytes)}
          {stats.done > 0 && ` · ${stats.done} converted`}
          {stats.failed > 0 && <span className="text-red-300"> · {stats.failed} failed</span>}
        </p>
        <div className="flex items-center gap-1">
          {stats.done > 0 && (
            <button type="button" onClick={queue.clearCompleted} className={secondaryButton}>
              <Broom size={14} aria-hidden /> Clear converted
            </button>
          )}
          <button type="button" onClick={queue.clearAll} className={secondaryButton}>
            <Trash size={14} aria-hidden /> Clear all
          </button>
        </div>
      </div>

      {preview && <PreviewDialog job={preview} onClose={() => setPreview(null)} />}

      <ul className="space-y-2">
        {jobs.map((job) => (
          <FileRow
            key={job.id}
            job={job}
            onPickTarget={openRowPicker}
            onRetry={queue.retry}
            onCancel={queue.cancel}
            onRemove={queue.removeJob}
            onPreview={openPreview}
          />
        ))}
      </ul>

      <div className="mt-4 flex flex-wrap items-center gap-3 rounded-md bg-[#2A2A32] px-4 py-3">
        <span className="text-sm text-gray-300">Convert all to</span>
        <button
          type="button"
          onClick={(e) => setPicker({ anchor: e.currentTarget, job: null })}
          disabled={bulkOptions.length === 0}
          aria-haspopup="dialog"
          className="flex min-w-24 items-center justify-between gap-2 rounded bg-gray-700 px-4 py-1.5 text-sm text-white transition-colors outline-none hover:bg-gray-600 disabled:cursor-not-allowed disabled:opacity-50"
        >
          <span>{bulkChoice ? formatById(bulkChoice)?.label : "Choose"}</span>
          <CaretDown size={12} aria-hidden />
        </button>
        {bulkNote && <span className="text-xs text-gray-400">{bulkNote}</span>}
        {showQuality && (
          <label
            className="ml-auto flex items-center gap-3 text-sm text-gray-300"
            title={`Applies to ${LOSSY_OUTPUTS.join(", ")}. Higher means better quality and larger files.`}
          >
            Quality
            <input
              type="range"
              min={10}
              max={100}
              step={5}
              value={queue.quality}
              onChange={(e) => queue.setQuality(Number(e.target.value))}
              className="w-28 accent-gray-300 sm:w-36"
              aria-valuetext={`${queue.quality}${queue.quality === 100 ? ", lossless WebP" : ""}`}
            />
            <span className="w-8 text-right tabular-nums text-white">{queue.quality}</span>
          </label>
        )}
      </div>

      <div className="sticky bottom-0 z-30 -mx-4 mt-4 bg-gradient-to-t from-[#1C1C22] from-70% to-transparent px-4 pt-4 pb-4 sm:-mx-8 sm:px-8">
        <ConvertButton
          ready={stats.ready}
          done={stats.done}
          doneName={stats.done === 1 ? jobs.find((j) => j.status === "done")?.result?.name : undefined}
          converting={converting}
          progress={stats.batchProgress}
          progressLabel={`Converting ${Math.min(stats.batchFinished + 1, stats.batchTotal)} of ${stats.batchTotal}`}
          idleLabel={label}
          zipping={zipping}
          onConvert={queue.convert}
          onDownload={() => void queue.downloadAll()}
        />
      </div>

      {picker && (
        <FormatPicker
          anchor={picker.anchor}
          title={picker.job ? `Convert ${picker.job.sourceLabel} to` : "Convert all files to"}
          options={picker.job ? picker.job.targets.map((id) => ({ id })) : bulkOptions}
          value={picker.job ? picker.job.target : bulkChoice}
          onSelect={selectFormat}
          onClose={closePicker}
          footer={
            picker.job ? undefined : "Files that can't be converted to the chosen format keep their current choice."
          }
        />
      )}
    </section>
  );
}
