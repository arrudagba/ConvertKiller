"use client";

import { CloudArrowUp } from "@phosphor-icons/react";
import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { ACCEPT, CATEGORY_LABELS, FORMATS, type Category } from "@/config/formats";

interface DropZoneProps {
  onFilesAdded: (files: File[]) => void;
  compact?: boolean;
}

const SUPPORTED = (Object.keys(CATEGORY_LABELS) as Category[]).map(
  (category) =>
    [
      CATEGORY_LABELS[category],
      FORMATS.filter((f) => f.input && f.category === category)
        .map((f) => f.label)
        .join(", "),
    ] as const,
);

const hasFiles = (e: DragEvent) => e.dataTransfer?.types.includes("Files") ?? false;

export function DropZone({ onFilesAdded, compact = false }: DropZoneProps) {
  const inputRef = useRef<HTMLInputElement>(null);
  const [dragging, setDragging] = useState(false);

  // Accept drops and pastes anywhere on the page, so a file dropped next to the zone is
  // added instead of being opened by the browser.
  useEffect(() => {
    let depth = 0;
    const onDragEnter = (e: DragEvent) => {
      if (!hasFiles(e)) return;
      depth++;
      setDragging(true);
    };
    const onDragLeave = (e: DragEvent) => {
      if (!hasFiles(e)) return;
      depth = Math.max(0, depth - 1);
      if (depth === 0) setDragging(false);
    };
    const onDragOver = (e: DragEvent) => {
      if (hasFiles(e)) e.preventDefault();
    };
    const onDrop = (e: DragEvent) => {
      if (!hasFiles(e)) return;
      e.preventDefault();
      depth = 0;
      setDragging(false);
      const files = Array.from(e.dataTransfer?.files ?? []);
      if (files.length) onFilesAdded(files);
    };
    const onPaste = (e: ClipboardEvent) => {
      const files = Array.from(e.clipboardData?.files ?? []);
      if (files.length) {
        e.preventDefault();
        onFilesAdded(files);
      }
    };
    window.addEventListener("dragenter", onDragEnter);
    window.addEventListener("dragleave", onDragLeave);
    window.addEventListener("dragover", onDragOver);
    window.addEventListener("drop", onDrop);
    window.addEventListener("paste", onPaste);
    return () => {
      window.removeEventListener("dragenter", onDragEnter);
      window.removeEventListener("dragleave", onDragLeave);
      window.removeEventListener("dragover", onDragOver);
      window.removeEventListener("drop", onDrop);
      window.removeEventListener("paste", onPaste);
    };
  }, [onFilesAdded]);

  const browse = () => inputRef.current?.click();
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.target !== e.currentTarget) return;
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      browse();
    }
  };

  return (
    <>
      <div
        role="button"
        tabIndex={0}
        aria-label="Add files. Drop them anywhere on the page, paste them, or press Enter to browse."
        onClick={browse}
        onKeyDown={onKeyDown}
        className={`group flex cursor-pointer flex-col items-center justify-center rounded-2xl border-2 border-dashed text-center transition-all duration-200 outline-none focus-visible:border-gray-300 ${
          compact ? "px-6 py-8 sm:py-10" : "px-6 py-16 sm:p-24"
        } ${dragging ? "scale-[1.01] border-gray-300 bg-[#23232b]" : "border-gray-600 hover:border-gray-500 hover:bg-[#202027]"}`}
      >
        <CloudArrowUp
          aria-hidden
          className={`text-gray-400 transition-transform duration-200 group-hover:-translate-y-0.5 ${
            dragging ? "-translate-y-1 text-gray-200" : ""
          } ${compact ? "mb-3 text-5xl" : "mb-6 text-7xl sm:text-8xl"}`}
        />
        <p className="mb-1 text-base text-gray-300">{dragging ? "Drop to add files" : "Drop or choose files"}</p>
        <p className="mb-6 text-xs text-gray-400">You can also paste them with Ctrl+V</p>

        <span className="rounded-md bg-gray-600 px-6 py-2 text-sm text-white transition-colors group-hover:bg-gray-500">
          Browse files
        </span>

        {!compact && (
          <dl className="mt-8 grid gap-1 text-xs text-gray-400">
            {SUPPORTED.map(([label, list]) => (
              <div key={label} className="flex flex-wrap justify-center gap-x-2">
                <dt>{label}:</dt>
                <dd>{list}</dd>
              </div>
            ))}
          </dl>
        )}
      </div>
      <input
        ref={inputRef}
        type="file"
        multiple
        accept={ACCEPT}
        className="hidden"
        tabIndex={-1}
        onChange={(e) => {
          if (e.target.files?.length) onFilesAdded(Array.from(e.target.files));
          e.target.value = "";
        }}
      />
    </>
  );
}
