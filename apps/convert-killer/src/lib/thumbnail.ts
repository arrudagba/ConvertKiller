/**
 * Small previews of the files in the list. They are drawn once at thumbnail size, so a
 * 12-megapixel photo costs a few kilobytes on screen instead of ~48 MB of decoded pixels.
 */

/** Longest side of a thumbnail: twice the 40 px slot, for high-density screens. */
const SIZE = 96;
/** Files above this are not previewed: decoding them only for a thumbnail is not worth it. */
const MAX_IMAGE_BYTES = 128 * 1024 ** 2;
/** Images the browser itself can decode. */
const BROWSER_IMAGES = new Set(["PNG", "JPG", "WEBP", "GIF", "BMP", "ICO", "AVIF"]);
const VIDEO_TIMEOUT_MS = 10_000;

export interface Thumbnail {
  url: string;
  /** Video length in seconds. */
  duration?: number;
}

// A few at a time: adding a folder of photos must not decode all of them at once.
const CONCURRENCY = 2;
let running = 0;
const waiting: (() => void)[] = [];

async function limited<T>(task: () => Promise<T>): Promise<T> {
  if (running >= CONCURRENCY) await new Promise<void>((resolve) => waiting.push(resolve));
  running += 1;
  try {
    return await task();
  } finally {
    running -= 1;
    waiting.shift()?.();
  }
}

function fit(width: number, height: number) {
  const scale = Math.min(1, SIZE / Math.max(width, height));
  return { width: Math.max(1, Math.round(width * scale)), height: Math.max(1, Math.round(height * scale)) };
}

async function draw(source: CanvasImageSource, width: number, height: number): Promise<string | null> {
  const size = fit(width, height);
  const canvas = document.createElement("canvas");
  canvas.width = size.width;
  canvas.height = size.height;
  const context = canvas.getContext("2d");
  if (!context) return null;
  context.drawImage(source, 0, 0, size.width, size.height);
  const blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, "image/webp", 0.85));
  return blob ? URL.createObjectURL(blob) : null;
}

async function imageThumbnail(file: File): Promise<Thumbnail | null> {
  const bitmap = await createImageBitmap(file);
  try {
    const url = await draw(bitmap, bitmap.width, bitmap.height);
    return url ? { url } : null;
  } finally {
    bitmap.close();
  }
}

/** First frame worth showing (a tenth into the video, at most one second), and the length. */
function videoThumbnail(file: File): Promise<Thumbnail | null> {
  return new Promise((resolve) => {
    const src = URL.createObjectURL(file);
    const video = document.createElement("video");
    let settled = false;
    const finish = (result: Thumbnail | null) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      video.removeAttribute("src");
      video.load();
      URL.revokeObjectURL(src);
      resolve(result);
    };
    const timer = setTimeout(() => finish(null), VIDEO_TIMEOUT_MS);
    video.muted = true;
    video.playsInline = true;
    video.preload = "auto";
    video.onerror = () => finish(null);
    video.onloadedmetadata = () => {
      const duration = Number.isFinite(video.duration) ? video.duration : 0;
      video.currentTime = Math.min(1, duration / 10);
    };
    video.onseeked = async () => {
      if (!video.videoWidth) return finish(null);
      const url = await draw(video, video.videoWidth, video.videoHeight);
      finish(url ? { url, duration: Number.isFinite(video.duration) ? video.duration : undefined } : null);
    };
    video.src = src;
  });
}

/** Whether the browser can show this kind of file at all. */
export function canPreview(formatId: string | undefined, category: string | undefined, size: number): boolean {
  if (!formatId) return false;
  if (category === "video") return true;
  return category === "image" && (formatId === "SVG" || BROWSER_IMAGES.has(formatId)) && size <= MAX_IMAGE_BYTES;
}

/** A thumbnail for the file, or `null` when the browser can't decode it. */
export function makeThumbnail(file: File, formatId: string, category: string): Promise<Thumbnail | null> {
  // SVG can't go through createImageBitmap in every browser, and is small: show it as is.
  if (formatId === "SVG") return Promise.resolve({ url: URL.createObjectURL(file) });
  return limited(() => (category === "video" ? videoThumbnail(file) : imageThumbnail(file))).catch(() => null);
}
