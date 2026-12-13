import { extensionOf, formatById, type FormatInfo } from "@/config/formats";

const ascii = (bytes: Uint8Array, start: number, text: string) =>
  [...text].every((c, i) => bytes[start + i] === c.charCodeAt(0));

const find = (bytes: Uint8Array, text: string, from = 0) => {
  for (let i = from; i <= bytes.length - text.length; i++) if (ascii(bytes, i, text)) return i;
  return -1;
};

/** Bytes read to identify a file: enough for an XML declaration and comment before `<svg`. */
const HEAD_BYTES = 1024;

/** Brands of an ISO base media file (MP4, MOV, M4A, HEIC): the major one first. */
function ftypBrands(b: Uint8Array): string[] {
  const size = (b[0] << 24) | (b[1] << 16) | (b[2] << 8) | b[3];
  const end = Math.min(Math.max(size, 16), b.length, 256);
  const brands: string[] = [];
  for (let i = 8; i + 4 <= end; i += 4) {
    if (i === 12) continue; // minor version
    brands.push(String.fromCharCode(b[i], b[i + 1], b[i + 2], b[i + 3]));
  }
  return brands;
}

/**
 * Identifies a file from its first bytes. Files are often misnamed or have no extension;
 * the signature is reliable for every binary input format the app reads. `extension`
 * settles containers shared by several formats (an MP4 file holding only audio is M4A).
 */
export function sniffBytes(b: Uint8Array, extension = ""): string | undefined {
  if (b.length < 12) return undefined;
  if (b[0] === 0x89 && ascii(b, 1, "PNG")) return "PNG";
  if (b[0] === 0xff && b[1] === 0xd8 && b[2] === 0xff) return "JPG";
  if (ascii(b, 0, "GIF8")) return "GIF";
  if (ascii(b, 0, "RIFF") && ascii(b, 8, "WEBP")) return "WEBP";
  if (ascii(b, 0, "RIFF") && ascii(b, 8, "WAVE")) return "WAV";
  if (ascii(b, 0, "II*\0") || ascii(b, 0, "MM\0*")) return "TIFF";
  if (b[0] === 0 && b[1] === 0 && b[2] === 1 && b[3] === 0) return "ICO";
  if (ascii(b, 0, "BM")) return "BMP";
  if (ascii(b, 0, "fLaC")) return "FLAC";
  if (ascii(b, 0, "OggS")) return find(b, "OpusHead", 28) >= 0 ? "OPUS" : "OGG";
  if (ascii(b, 4, "ftyp")) {
    const brands = ftypBrands(b);
    if (brands.some((x) => ["heic", "heix", "heim", "heis", "hevc", "hevx"].includes(x))) return "HEIC";
    if (brands.includes("avif")) return undefined; // AVIF is not an input format
    if (brands.includes("mif1")) return "HEIC";
    if (brands[0] === "M4A " || brands[0] === "M4B ") return "M4A";
    if (brands[0] === "qt  ") return "MOV";
    // Generic brands (isom, mp41, mp42...) are used for audio-only files too.
    if (extension === "m4a") return "M4A";
    if (extension === "mov" || extension === "qt") return "MOV";
    return "MP4";
  }
  if (b[0] === 0x1a && b[1] === 0x45 && b[2] === 0xdf && b[3] === 0xa3) {
    return find(b, "webm") >= 0 ? "WEBM" : "MKV";
  }
  if (ascii(b, 0, "ID3")) return "MP3";
  if (b[0] === 0xff && (b[1] & 0xf6) === 0xf0) return "AAC"; // ADTS sync, layer 0
  if (b[0] === 0xff && (b[1] & 0xe0) === 0xe0) return "MP3"; // MPEG audio frame sync
  if (b[0] === 0x1f && b[1] === 0x8b && extension === "svgz") return "SVG";
  if (ascii(b, 0, "%PDF-") || (extension === "pdf" && find(b, "%PDF-") >= 0)) return "PDF";
  // Word and PowerPoint files are ZIP packages; the first parts usually name the kind.
  if (ascii(b, 0, "PK\x03\x04")) {
    if (extension === "docx" || find(b, "word/") >= 0) return "DOCX";
    if (extension === "pptx" || find(b, "ppt/") >= 0) return "PPTX";
    return undefined;
  }
  // Text formats: only SVG is recognizable; the others go by their extension.
  const start = new TextDecoder().decode(b.subarray(0, HEAD_BYTES)).trimStart();
  if ((start.startsWith("<?xml") || start.startsWith("<!--") || start.startsWith("<svg")) && start.includes("<svg"))
    return "SVG";
  return undefined;
}

export async function sniffFile(file: File): Promise<FormatInfo | undefined> {
  try {
    const head = new Uint8Array(await file.slice(0, HEAD_BYTES).arrayBuffer());
    const id = sniffBytes(head, extensionOf(file.name));
    const format = id ? formatById(id) : undefined;
    return format?.input ? format : undefined;
  } catch {
    return undefined;
  }
}
