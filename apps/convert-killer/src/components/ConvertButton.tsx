"use client";

import { DownloadSimple, FileZip, Lightning } from "@phosphor-icons/react";
import { useEffect, useState, type CSSProperties } from "react";

/**
 * The shape of the button, in order: a button, stretching into a bar, the bar filling,
 * then the full bar shrinking and growing back into a button.
 */
type Phase = "button" | "stretch" | "bar" | "shrink" | "grow";

/** How long each change of shape takes, in milliseconds. */
const STRETCH_MS = 450;
const FILL_MS = 350;
const SHRINK_MS = 280;
const GROW_MS = 420;
const DOT_HOLD_MS = 90;

const BUTTON: CSSProperties = { width: "min(100%, 28rem)", height: "3.75rem", borderRadius: "0.5rem" };
const BAR: CSSProperties = { width: "100%", height: "0.625rem", borderRadius: "9999px" };
const DOT: CSSProperties = { width: "0.625rem", height: "0.625rem", borderRadius: "9999px" };

const SHAPES: Record<Phase, CSSProperties> = {
  button: BUTTON,
  stretch: BAR,
  bar: BAR,
  shrink: DOT,
  grow: BUTTON,
};

const EASING: Record<Phase, string> = {
  button: "ease-out",
  stretch: "cubic-bezier(0.65, 0, 0.35, 1)",
  bar: "ease-out",
  shrink: "cubic-bezier(0.55, 0, 1, 0.45)",
  grow: "cubic-bezier(0.34, 1.4, 0.64, 1)",
};

const DURATION: Record<Phase, number> = { button: 0, stretch: STRETCH_MS, bar: 0, shrink: SHRINK_MS, grow: GROW_MS };

function prefersReducedMotion() {
  return typeof window !== "undefined" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

export interface ConvertButtonProps {
  /** Files with a format picked and not converted yet. */
  ready: number;
  /** Converted files, ready to download. */
  done: number;
  /** Name of the converted file, when there is only one. */
  doneName?: string;
  /** Whether a conversion is running. */
  converting: boolean;
  /** Progress of the running conversion, 0 to 1. */
  progress: number;
  /** Shown while converting, e.g. "Converting 2 of 5". */
  progressLabel: string;
  /** Shown when there is nothing to convert or download. */
  idleLabel: string;
  zipping: boolean;
  onConvert: () => void;
  onDownload: () => void;
}

export function ConvertButton({
  ready,
  done,
  doneName,
  converting,
  progress,
  progressLabel,
  idleLabel,
  zipping,
  onConvert,
  onDownload,
}: ConvertButtonProps) {
  const [phase, setPhase] = useState<Phase>(converting ? "bar" : "button");

  // Moves through the shapes. Each step waits for the previous change of shape to end.
  useEffect(() => {
    const fast = prefersReducedMotion();
    const after = (ms: number, next: Phase) => {
      const timer = setTimeout(() => setPhase(next), fast ? 0 : ms);
      return () => clearTimeout(timer);
    };
    if (converting && (phase === "button" || phase === "grow")) return after(0, "stretch");
    if (phase === "stretch") return after(STRETCH_MS, "bar");
    // The bar fills up to the end before it turns back into a button.
    if (!converting && phase === "bar") return after(FILL_MS + 120, "shrink");
    // A short pause as a dot, so the bar is seen to close before the button opens.
    if (phase === "shrink") return after(SHRINK_MS + DOT_HOLD_MS, "grow");
    if (phase === "grow" && !converting) return after(GROW_MS, "button");
  }, [phase, converting]);

  const isBar = phase === "stretch" || phase === "bar";
  const inMotion = phase !== "button";
  const pct = Math.round(progress * 100);
  // The bar starts empty while it stretches and is full once the conversion ends.
  const fill = phase === "bar" ? (converting ? progress : 1) : 0;

  const mode = ready > 0 ? "convert" : done > 0 && !converting ? "download" : "idle";
  const enabled = phase === "button" && mode !== "idle" && !(mode === "download" && zipping);

  let content: React.ReactNode = idleLabel;
  if (mode === "convert") {
    content = (
      <>
        <Lightning size={20} weight="fill" aria-hidden />
        Convert {ready === 1 ? "1 file" : `${ready} files`}
      </>
    );
  } else if (mode === "download") {
    content =
      done === 1 ? (
        <>
          <DownloadSimple size={20} weight="bold" aria-hidden />
          <span className="truncate">Download {doneName ?? "file"}</span>
        </>
      ) : (
        <>
          {zipping ? (
            <DownloadSimple size={20} className="animate-bounce" aria-hidden />
          ) : (
            <FileZip size={20} aria-hidden />
          )}
          {zipping ? "Preparing ZIP…" : `Download all ${done} as ZIP`}
        </>
      );
  }

  const colors =
    isBar || phase === "shrink"
      ? "bg-gray-700 text-transparent"
      : mode === "idle"
        ? "bg-gray-700 text-gray-300 cursor-not-allowed"
        : `bg-green-700 text-white ${enabled ? "cursor-pointer hover:bg-green-600" : "cursor-progress"}`;

  const shape = SHAPES[phase];
  const duration = DURATION[phase];

  return (
    <div className="relative flex h-[3.75rem] items-center justify-center">
      <p
        role="progressbar"
        aria-label="Conversion progress"
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={isBar ? pct : undefined}
        aria-hidden={!isBar}
        className={`absolute inset-x-0 top-0 text-center text-sm text-gray-300 tabular-nums transition-opacity duration-200 ${
          phase === "bar" ? "opacity-100" : "opacity-0"
        }`}
      >
        {converting ? `${progressLabel}… ${pct}%` : "Done"}
      </p>
      <button
        type="button"
        aria-disabled={!enabled}
        disabled={mode === "idle" && !inMotion}
        onClick={() => {
          if (!enabled) return;
          if (mode === "convert") {
            setPhase("stretch");
            onConvert();
          } else onDownload();
        }}
        className={`relative flex items-center justify-center gap-2 overflow-hidden px-6 text-base font-semibold whitespace-nowrap shadow-lg sm:text-lg ${colors}`}
        style={{
          ...shape,
          transitionProperty: "width, height, border-radius, background-color, color",
          transitionDuration: `${duration}ms, ${duration}ms, ${duration}ms, 150ms, 150ms`,
          transitionTimingFunction: EASING[phase],
          paddingInline: isBar || phase === "shrink" ? 0 : undefined,
        }}
      >
        {/* The filling part of the bar, and then the full bar that shrinks into the button. */}
        <span
          aria-hidden
          className="absolute inset-y-0 left-0 bg-green-600"
          style={{
            width: phase === "shrink" ? "100%" : `${fill * 100}%`,
            opacity: phase === "bar" || phase === "shrink" ? 1 : 0,
            transition: `width ${FILL_MS}ms ease-out, opacity 150ms`,
          }}
        />
        <span
          className={`relative flex min-w-0 items-center gap-2 transition-opacity ${
            phase === "button" || phase === "grow" ? "opacity-100 delay-150 duration-200" : "opacity-0 duration-100"
          }`}
        >
          {phase === "button" || phase === "grow" ? content : null}
        </span>
      </button>
    </div>
  );
}
