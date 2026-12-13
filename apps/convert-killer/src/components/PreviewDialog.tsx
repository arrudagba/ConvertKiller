"use client";

import { X } from "@phosphor-icons/react";
import { useEffect, useRef, useState } from "react";
import type { Job } from "@/hooks/useConversionQueue";
import { formatBytes } from "@/lib/format";

/**
 * Full-size view of a file in the list: plays videos and shows images. The file is read
 * straight from the disk through a blob URL, which is released when the dialog closes.
 */
export function PreviewDialog({ job, onClose }: { job: Job; onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const media = useRef<HTMLVideoElement & HTMLImageElement>(null);
  const [failed, setFailed] = useState(false);
  const video = job.category === "video";

  // The blob URL lives exactly as long as the element that shows it.
  useEffect(() => {
    const element = media.current;
    if (!element) return;
    const src = URL.createObjectURL(job.file);
    element.src = src;
    return () => {
      element.removeAttribute("src");
      if (video) element.load();
      URL.revokeObjectURL(src);
    };
  }, [job.file, video]);

  useEffect(() => {
    const element = dialog.current;
    if (element && !element.open) element.showModal();
  }, []);

  return (
    <dialog
      ref={dialog}
      aria-label={`Preview of ${job.name}`}
      onClose={onClose}
      // A click on the backdrop lands on the dialog element itself.
      onClick={(e) => e.target === e.currentTarget && dialog.current?.close()}
      className="m-auto max-h-[92vh] w-auto max-w-[94vw] overflow-hidden rounded-lg bg-[#1E1E24] p-0 text-white shadow-2xl backdrop:bg-black/80"
    >
      <div className="flex items-center justify-between gap-4 border-b border-white/10 px-4 py-2">
        <p className="min-w-0 truncate text-sm" title={job.name}>
          {job.name} <span className="text-xs text-gray-400">· {formatBytes(job.size)}</span>
        </p>
        <button
          type="button"
          onClick={() => dialog.current?.close()}
          aria-label="Close preview"
          className="inline-flex h-8 w-8 shrink-0 items-center justify-center rounded text-gray-400 transition-colors hover:bg-white/10 hover:text-white"
        >
          <X size={18} aria-hidden />
        </button>
      </div>
      <div className="flex items-center justify-center bg-black">
        {failed ? (
          <p className="px-8 py-16 text-sm text-gray-300">
            This browser can&apos;t play this file. It can still be converted.
          </p>
        ) : video ? (
          <video
            ref={media}
            controls
            autoPlay
            playsInline
            onError={() => setFailed(true)}
            className="block max-h-[calc(92vh-3rem)] max-w-[94vw]"
          />
        ) : (
          // eslint-disable-next-line @next/next/no-img-element -- local blob URL, nothing to optimize
          <img
            ref={media}
            alt={job.name}
            onError={() => setFailed(true)}
            className="block max-h-[calc(92vh-3rem)] max-w-[94vw] object-contain"
          />
        )}
      </div>
    </dialog>
  );
}
