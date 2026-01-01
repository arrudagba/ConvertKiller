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

  const getStatusBadge = (status: FileJob["status"]) => {
    switch (status) {
      case "READY":
        return { icon: "⏸", color: "bg-gray-600 text-gray-200", label: "Ready" };
      case "PROCESSING":
        return { icon: "⚙️", color: "bg-blue-600 text-white animate-pulse", label: "Processing..." };
      case "DONE":
        return { icon: "✓", color: "bg-green-600 text-white", label: "Done" };
      case "ERROR":
        return { icon: "✗", color: "bg-red-600 text-white", label: "Error" };
      default:
        return { icon: "?", color: "bg-gray-600 text-gray-400", label: "Unknown" };
    }
  };

  const handleDownload = (job: FileJob) => {
    if (!job.downloadUrl || !job.targetFormat) return;
    
    const a = document.createElement("a");
    a.href = job.downloadUrl;
    a.download = `${job.name.split(".")[0]}.${job.targetFormat.toLowerCase()}`;
    document.body.appendChild(a);
    a.click();
    document.body.removeChild(a);
  };

  return (
    <>
      <div className="mt-8 space-y-2">
        {jobs.map((job) => {
          const statusBadge = getStatusBadge(job.status);
          const isLocked = job.status === "PROCESSING";
          
          return (
            <div
              key={job.id}
              className={`relative bg-[#2A2A32] text-white rounded-md px-4 py-3 flex items-center gap-4 text-sm transition-opacity ${
                isLocked ? "opacity-80" : ""
              }`}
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
                    if (isLocked) return;
                    setSelectorOpen(job.id);
                  }}
                  disabled={isLocked}
                  className={`rounded px-3 py-1 text-xs outline-none transition-colors min-w-15 ${
                    isLocked
                      ? "bg-gray-800 text-gray-500 cursor-not-allowed"
                      : job.targetFormat && !isValidConversion(job.sourceFormat, job.targetFormat)
                      ? "bg-red-700 hover:bg-red-600 text-white"
                      : "bg-gray-700 hover:bg-gray-600 text-white"
                  }`}
                >
                  {job.targetFormat || "..."}
                </button>
              </div>

              {/* Status Badge */}
              <div className={`flex items-center gap-1.5 px-2.5 py-1 rounded-full text-xs font-medium ${statusBadge.color}`}>
                <span>{statusBadge.icon}</span>
                <span>{statusBadge.label}</span>
              </div>

              {/* Download button for completed jobs */}
              {job.status === "DONE" && job.downloadUrl && (
                <button
                  onClick={() => handleDownload(job)}
                  className="bg-green-600 hover:bg-green-500 text-white px-3 py-1 rounded text-xs font-medium transition-colors"
                  title="Download converted file"
                >
                  ⬇ Download
                </button>
              )}

              {/* Error message with tooltip */}
              {job.error && (
                <div className="flex items-center gap-1 max-w-45">
                  <span className="text-red-400 text-xs truncate" title={job.error}>
                    {job.error}
                  </span>
                </div>
              )}

              {/* Size */}
              <span className="text-gray-300 text-xs w-16 text-right">
                {formatSize(job.size)}
              </span>

              {/* Remove button - disabled during processing */}
              <button
                onClick={() => onRemoveJob(job.id)}
                disabled={job.status === "PROCESSING"}
                className={`ml-2 text-lg ${
                  job.status === "PROCESSING"
                    ? "text-gray-600 cursor-not-allowed"
                    : "text-gray-400 hover:text-white"
                }`}
              >
                ✕
              </button>
              {/* Format Selector Modal - Individual (positioned relative to row) */}
              {selectorOpen === job.id && (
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
                    onUpdateFormat(job.id, format);
                    setSelectorOpen(null);
                  }}
                  onClose={() => setSelectorOpen(null)}
                />
              )}            </div>
          );
        })}
      </div>

      {/* Bulk Convert Section */}
      <div className="relative mt-4 bg-[#2A2A32] rounded-md px-4 py-3 flex items-center gap-3">
        <span className="text-gray-300 text-sm">Convert all to</span>
        <div className="relative">
          <button
            onClick={() => setBulkSelectorOpen(true)}
            className="bg-gray-700 hover:bg-gray-600 text-white rounded px-4 py-1.5 text-sm outline-none transition-colors min-w-20 flex items-center justify-between gap-2"
          >
            <span>...</span>
            <span className="text-xs">▼</span>
          </button>
          
          {/* Format Selector Modal - Bulk (positioned relative to button) */}
          {bulkSelectorOpen && (
            <FormatSelector
              value="..."
              onChange={(format) => {
                onBulkFormat(format);
                setBulkSelectorOpen(false);
              }}
              onClose={() => setBulkSelectorOpen(false)}
              isBulk={true}
            />
          )}
        </div>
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
    </>
  );
}
