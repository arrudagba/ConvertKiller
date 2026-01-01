"use client";

import { useConversionQueue } from "@/hooks/useConversionQueue";
import { DropZone } from "@/components/DropZone";
import { FileList } from "@/components/FileList";

export default function Page() {
  const {
    jobs,
    addFiles,
    removeJob,
    updateJobFormat,
    setBulkFormat,
    getReadyJobs,
  } = useConversionQueue();

  const handleConvert = () => {
    const readyJobs = getReadyJobs();
    const fileNames = readyJobs
      .map((job) => `${job.name} → ${job.targetFormat}`)
      .join("\n");
    alert(`Files ready to convert:\n\n${fileNames}`);
  };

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
          onConvert={handleConvert}
        />
      )}
    </main>
  );
}