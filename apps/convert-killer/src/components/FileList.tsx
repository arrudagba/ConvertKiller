import { useState } from "react";
import { FileJob } from "@/models/FileJob";
import { FormatSelector } from "./FormatSelector";
import { isValidConversion } from "@/utils/conversionValidator";

type FileListProps = {
  jobs: FileJob[];
  onRemoveJob: (jobId: string) => void;
  onUpdateFormat: (jobId: string, format: string) => void;
  onBulkFormat: (format: string) => void;
  onConvert: () => void;
};

function formatSize(bytes: number) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function FileList({
  jobs,
  onRemoveJob,
  onUpdateFormat,
  onBulkFormat,
  onConvert,
}: FileListProps) {
  const [selectorOpen, setSelectorOpen] = useState<string | null>(null);
  const [bulkSelectorOpen, setBulkSelectorOpen] = useState(false);

  const allJobsHaveFormat = jobs.every((job) => job.targetFormat !== null);

  const getStatusColor = (status: FileJob["status"]) => {
    switch (status) {
      case "READY":
        return "text-green-400";
      case "PROCESSING":
        return "text-blue-400";
      case "DONE":
        return "text-green-500";
      case "ERROR":
        return "text-red-400";
      default:
        return "text-gray-400";
    }
  };

  return (
    <>
      <div className="mt-8 space-y-2">
        {jobs.map((job) => (
          <div
            key={job.id}
            className="bg-[#2A2A32] text-white rounded-md px-4 py-3 flex items-center gap-4 text-sm"
          >
            {/* Icon */}
            <div className="w-8 h-8 flex items-center justify-center bg-gray-700 rounded">
              📄
            </div>

            {/* File name */}
            <span className="flex-1 truncate">{job.name}</span>

            {/* Conversion arrow */}
            <div className="flex items-center gap-2 text-gray-200">
              <span className="text-xs bg-gray-700 px-2 py-1 rounded">
                {job.sourceFormat}
              </span>
              <span className="opacity-70">→</span>
              <button
                onClick={() => {
                  if (job.status === "PROCESSING" || job.status === "DONE") return;
                  setSelectorOpen(job.id);
                }}
                disabled={job.status === "PROCESSING" || job.status === "DONE"}
                className={`rounded px-3 py-1 text-xs outline-none transition-colors min-w-[60px] ${
                  job.status === "PROCESSING" || job.status === "DONE"
                    ? "bg-gray-800 text-gray-500 cursor-not-allowed"
                    : job.targetFormat && !isValidConversion(job.sourceFormat, job.targetFormat)
                    ? "bg-red-700 hover:bg-red-600 text-white"
                    : "bg-gray-700 hover:bg-gray-600 text-white"
                }`}
              >
                {job.targetFormat || "..."}
              </button>
            </div>

            {/* Status */}
            <span className={`text-xs font-semibold uppercase ${getStatusColor(job.status)}`}>
              {job.status}
            </span>

            {/* Error message */}
            {job.error && (
              <span className="text-red-400 text-xs max-w-[200px] truncate" title={job.error}>
                {job.error}
              </span>
            )}

            {/* Size */}
            <span className="text-gray-300 text-xs w-16 text-right">
              {formatSize(job.size)}
            </span>

            {/* Remove */}
            <button
              onClick={() => onRemoveJob(job.id)}
              className="text-gray-400 hover:text-white ml-2 text-lg"
            >
              ✕
            </button>
          </div>
        ))}
      </div>

      {/* Bulk Convert Section */}
      <div className="mt-4 bg-[#2A2A32] rounded-md px-4 py-3 flex items-center gap-3">
        <span className="text-gray-300 text-sm">Convert all to</span>
        <button
          onClick={() => setBulkSelectorOpen(true)}
          className="bg-gray-700 hover:bg-gray-600 text-white rounded px-4 py-1.5 text-sm outline-none transition-colors min-w-[80px] flex items-center justify-between gap-2"
        >
          <span>...</span>
          <span className="text-xs">▼</span>
        </button>
      </div>

      <button
        onClick={onConvert}
        disabled={!allJobsHaveFormat}
        className={`mt-4 w-full px-6 py-4 rounded-lg text-lg font-semibold transition-colors shadow-lg ${
          !allJobsHaveFormat
            ? "bg-gray-600 text-gray-400 cursor-not-allowed"
            : "bg-green-600 hover:bg-green-500 text-white"
        }`}
      >
        Convert NOW!
      </button>

      {/* Format Selector Modal - Individual */}
      {selectorOpen !== null && (() => {
        const job = jobs.find((j) => j.id === selectorOpen);
        return job ? (
          <FormatSelector
            value={job.targetFormat || "..."}
            onChange={(format) => {
              if (!isValidConversion(job.sourceFormat, format)) {
                alert(
                  `Invalid conversion: ${job.sourceFormat} → ${format}\n\n` +
                  `Only conversions within the same category are supported.`
                );
                return;
              }
              onUpdateFormat(selectorOpen, format);
              setSelectorOpen(null);
            }}
            onClose={() => setSelectorOpen(null)}
          />
        ) : null;
      })()}

      {/* Format Selector Modal - Bulk */}
      {bulkSelectorOpen && (
        <FormatSelector
          value="..."
          onChange={(format) => {
            onBulkFormat(format);
            setBulkSelectorOpen(false);
          }}
          onClose={() => setBulkSelectorOpen(false)}
        />
      )}
    </>
  );
}
