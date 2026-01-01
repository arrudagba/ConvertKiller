/**
 * Worker Contract Types
 * Defines the communication protocol between main thread and worker.
 * These types ensure type safety across the worker boundary.
 */

export type ConversionCategory = "image" | "audio" | "video" | "document";

// Messages sent TO the worker
export type WorkerInputMessage =
  | {
      type: "CONVERT";
      id: string;
      source: string;
      target: string;
      buffer: ArrayBuffer;
    }
  | {
      type: "CANCEL";
      id: string;
    };

// Messages received FROM the worker
export type WorkerOutputMessage =
  | {
      type: "SUCCESS";
      id: string;
      result: Uint8Array;
    }
  | {
      type: "ERROR";
      id: string;
      error: string;
    }
  | {
      type: "PROGRESS";
      id: string;
      progress: number; // 0-100
    };

// For legacy compatibility (will be deprecated)
export interface LegacyConversionMessage {
  id: string;
  source?: string;
  target?: string;
  buffer?: ArrayBuffer;
  result?: Uint8Array;
  error?: string;
}

/**
 * Format to category mapping.
 * Used by both worker and main thread for consistency.
 */
export const FORMAT_CATEGORIES: Record<string, ConversionCategory> = {
  // Images
  PNG: "image",
  JPG: "image",
  JPEG: "image",
  WEBP: "image",
  BMP: "image",
  TIFF: "image",
  GIF: "image",
  SVG: "image",
  ICO: "image",

  // Videos
  MP4: "video",
  WEBM: "video",
  MKV: "video",
  MOV: "video",
  AVI: "video",
  MPEG: "video",

  // Audios
  MP3: "audio",
  WAV: "audio",
  FLAC: "audio",
  OGG: "audio",
  OPUS: "audio",
  AAC: "audio",
  M4A: "audio",

  // Documents
  TXT: "document",
  MD: "document",
  HTML: "document",
};

/**
 * Gets the category for a given format.
 */
export function getFormatCategory(format: string): ConversionCategory | null {
  return FORMAT_CATEGORIES[format.toUpperCase()] || null;
}

/**
 * Checks if a format is supported.
 */
export function isFormatSupported(format: string): boolean {
  return format.toUpperCase() in FORMAT_CATEGORIES;
}
