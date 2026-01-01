"use client";

import { useConversionQueue } from "@/hooks/useConversionQueue";
import { DropZone } from "@/components/DropZone";
import { FileList } from "@/components/FileList";

export default function Page() {
  const {
    jobs,
    isProcessing,
    addFiles,
    removeJob,
    updateJobFormat,
    setBulkFormat,
    startConversion,
  } = useConversionQueue();

  return (
    <main
      className="min-h-screen bg-[#1C1C22] p-8 relative"
      style={{ fontFamily: "JetBrains Mono, monospace" }}
    >
      <h1 className="text-white text-xl mb-8">ConvertKiller</h1>

      <DropZone onFilesAdded={addFiles} />

      {jobs.length > 0 && (
        <FileList
          jobs={jobs}
          onRemoveJob={removeJob}
          onUpdateFormat={updateJobFormat}
          onBulkFormat={setBulkFormat}
          onConvert={startConversion}
        />
      )}

      {isProcessing && (
        <div className="fixed bottom-4 right-4 bg-blue-600 text-white px-4 py-2 rounded-lg shadow-lg flex items-center gap-2 animate-pulse">
          <span className="inline-block w-2 h-2 bg-white rounded-full animate-bounce" />
          <span>Processing conversions...</span>
        </div>
      )}
    </main>
  );
}