"use client";

import { LockSimple } from "@phosphor-icons/react";
import { DropZone } from "@/components/DropZone";
import { FileList } from "@/components/FileList";
import { useConversionQueue } from "@/hooks/useConversionQueue";

export default function Page() {
  const queue = useConversionQueue();
  const hasJobs = queue.jobs.length > 0;

  return (
    <main className="relative mx-auto min-h-screen max-w-6xl px-4 pt-6 sm:px-8 sm:pt-8">
      <header className="mb-6 flex flex-wrap items-center justify-between gap-3 sm:mb-8">
        <h1 className="text-xl text-white">ConvertKiller</h1>
        <p className="flex items-center gap-1.5 text-xs text-gray-400">
          <LockSimple size={14} aria-hidden />
          Converted on your device. Files are never uploaded.
        </p>
      </header>

      <DropZone onFilesAdded={queue.addFiles} compact={hasJobs} />

      {hasJobs && <FileList queue={queue} />}

      <div role="status" aria-live="polite" className="sr-only">
        {queue.announcement}
      </div>
    </main>
  );
}
