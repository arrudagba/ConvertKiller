"use client";

import { Check, MagnifyingGlass, X } from "@phosphor-icons/react";
import {
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import { CATEGORY_LABELS, formatById, type Category } from "@/config/formats";

export interface PickerOption {
  id: string;
  /** Small hint under the label, e.g. "3 of 5 files". */
  hint?: string;
}

interface FormatPickerProps {
  anchor: HTMLElement | null;
  title: string;
  options: PickerOption[];
  value?: string | null;
  onSelect: (id: string) => void;
  onClose: () => void;
  footer?: ReactNode;
}

const PANEL_WIDTH = 360;
const MARGIN = 8;
const MOBILE_BREAKPOINT = 640;

const FOCUSABLE = 'button:not([disabled]), input:not([disabled]), [tabindex]:not([tabindex="-1"])';

export function FormatPicker({ anchor, title, options, value, onSelect, onClose, footer }: FormatPickerProps) {
  const titleId = useId();
  const panelRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const [query, setQuery] = useState("");
  const [position, setPosition] = useState<{ top: number; left: number } | null>(null);
  const [isMobile, setIsMobile] = useState(false);

  const groups = useMemo(() => {
    const q = query.trim().toLowerCase();
    const map = new Map<Category, PickerOption[]>();
    for (const option of options) {
      const format = formatById(option.id);
      if (!format || (q && !format.label.toLowerCase().includes(q))) continue;
      map.set(format.category, [...(map.get(format.category) ?? []), option]);
    }
    return [...map.entries()];
  }, [options, query]);

  // Anchor the panel to its trigger on desktop; use a bottom sheet on small screens.
  useLayoutEffect(() => {
    const place = () => {
      const mobile = window.innerWidth < MOBILE_BREAKPOINT;
      setIsMobile(mobile);
      if (mobile || !anchor || !panelRef.current) return setPosition(null);
      const rect = anchor.getBoundingClientRect();
      const height = panelRef.current.offsetHeight;
      const left = Math.min(Math.max(rect.right - PANEL_WIDTH, MARGIN), window.innerWidth - PANEL_WIDTH - MARGIN);
      const below = rect.bottom + MARGIN;
      const top = below + height <= window.innerHeight - MARGIN ? below : Math.max(MARGIN, rect.top - height - MARGIN);
      setPosition({ top, left });
    };
    place();
    window.addEventListener("resize", place);
    window.addEventListener("scroll", place, true);
    return () => {
      window.removeEventListener("resize", place);
      window.removeEventListener("scroll", place, true);
    };
  }, [anchor, groups.length]);

  // Focus the search field (or first option) on open and give focus back to the trigger on close.
  useEffect(() => {
    const first = searchRef.current ?? panelRef.current?.querySelector<HTMLElement>(FOCUSABLE);
    first?.focus();
    return () => anchor?.focus();
  }, [anchor]);

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key === "Escape") {
      e.stopPropagation();
      onClose();
      return;
    }
    if (e.key !== "Tab" || !panelRef.current) return;
    const items = [...panelRef.current.querySelectorAll<HTMLElement>(FOCUSABLE)];
    if (!items.length) return;
    const [first, last] = [items[0], items[items.length - 1]];
    if (e.shiftKey && document.activeElement === first) {
      e.preventDefault();
      last.focus();
    } else if (!e.shiftKey && document.activeElement === last) {
      e.preventDefault();
      first.focus();
    }
  };

  const panelClass = isMobile
    ? "fixed inset-x-0 bottom-0 max-h-[80vh] rounded-t-2xl animate-sheet-in"
    : "fixed max-h-[min(28rem,calc(100vh-1rem))] rounded-lg animate-pop-in";

  return (
    <>
      <div
        className={`fixed inset-0 z-40 ${isMobile ? "bg-black/60 animate-fade-in" : ""}`}
        onClick={onClose}
        aria-hidden="true"
      />
      <div
        ref={panelRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        onKeyDown={onKeyDown}
        className={`${panelClass} z-50 flex flex-col bg-[#2A2A32] shadow-2xl ring-1 ring-white/10`}
        style={
          isMobile ? undefined : { width: PANEL_WIDTH, top: position?.top ?? -9999, left: position?.left ?? -9999 }
        }
      >
        <div className="flex items-center justify-between gap-2 px-4 pt-4 pb-3">
          <h2 id={titleId} className="text-sm text-white">
            {title}
          </h2>
          <button
            type="button"
            onClick={onClose}
            className="rounded p-1 text-gray-400 transition-colors hover:bg-white/10 hover:text-white"
            aria-label="Close"
          >
            <X size={18} />
          </button>
        </div>

        {options.length > 6 && (
          <div className="px-4 pb-3">
            <label className="relative block">
              <span className="sr-only">Search formats</span>
              <MagnifyingGlass
                className="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-gray-400"
                size={18}
              />
              <input
                ref={searchRef}
                type="search"
                placeholder="Search"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                className="w-full rounded-md bg-[#1C1C22] py-2 pr-3 pl-10 text-sm text-white placeholder:text-gray-400 outline-none focus-visible:ring-2 focus-visible:ring-gray-400"
              />
            </label>
          </div>
        )}

        <div className="flex-1 overflow-y-auto border-t border-gray-700 px-4 py-3">
          {groups.length === 0 && <p className="py-6 text-center text-sm text-gray-400">No format matches “{query}”</p>}
          {groups.map(([category, items]) => (
            <section key={category} className="mb-3 last:mb-0" aria-label={CATEGORY_LABELS[category]}>
              {(groups.length > 1 || options.length > 6) && (
                <h3 className="mb-2 text-xs tracking-wide text-gray-400 uppercase">{CATEGORY_LABELS[category]}</h3>
              )}
              <div className="grid grid-cols-3 gap-2">
                {items.map((option) => {
                  const selected = option.id === value;
                  return (
                    <button
                      key={option.id}
                      type="button"
                      onClick={() => onSelect(option.id)}
                      aria-pressed={selected}
                      className={`flex flex-col items-center justify-center gap-0.5 rounded px-3 py-2 text-sm transition-colors ${
                        selected ? "bg-gray-500 text-white" : "bg-[#3A3A42] text-white hover:bg-gray-600"
                      }`}
                    >
                      <span className="flex items-center gap-1">
                        {selected && <Check size={14} weight="bold" aria-hidden />}
                        {formatById(option.id)?.label}
                      </span>
                      {option.hint && <span className="text-[10px] text-gray-300">{option.hint}</span>}
                    </button>
                  );
                })}
              </div>
            </section>
          ))}
        </div>

        {footer && <div className="border-t border-gray-700 px-4 py-3 text-xs text-gray-300">{footer}</div>}
      </div>
    </>
  );
}
