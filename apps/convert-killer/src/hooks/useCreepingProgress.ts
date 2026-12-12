"use client";

import { useEffect, useState } from "react";

/**
 * Smooths progress between sparse updates: the displayed value eases from `progress`
 * towards `cap` (where the next update is expected) without ever reaching it, so long
 * steps such as encoding a large image still show movement.
 */
export function useCreepingProgress(progress: number, cap: number, active: boolean): number {
  // `forCap` ties the eased value to the step it was computed for.
  const [state, setState] = useState({ value: progress, forCap: cap });

  useEffect(() => {
    if (!active || cap <= progress) return;
    const timer = setInterval(() => {
      setState((s) => {
        const base = s.forCap === cap ? Math.max(s.value, progress) : progress;
        return { value: base + (cap - base) * 0.06, forCap: cap };
      });
    }, 120);
    return () => clearInterval(timer);
  }, [progress, cap, active]);

  if (!active || state.forCap !== cap) return progress;
  return Math.min(Math.max(state.value, progress), cap);
}
