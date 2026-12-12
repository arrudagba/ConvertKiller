import { formatById, type FormatInfo } from "@/config/formats";

const ascii = (bytes: Uint8Array, start: number, text: string) =>
  [...text].every((c, i) => bytes[start + i] === c.charCodeAt(0));

/**
 * Identifies a file from its first bytes. Files are often misnamed or have no extension;
 * the signature is reliable for every input format the app reads.
 */
export function sniffBytes(b: Uint8Array): string | undefined {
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
  if (ascii(b, 0, "OggS")) {
    for (let i = 28; i < b.length - 8; i++) if (ascii(b, i, "OpusHead")) return "OPUS";
    return "OGG";
  }
  if (ascii(b, 4, "ftyp") && (ascii(b, 8, "M4A ") || ascii(b, 8, "M4B "))) return "M4A";
  if (ascii(b, 0, "ID3")) return "MP3";
  if (b[0] === 0xff && (b[1] & 0xf6) === 0xf0) return "AAC"; // ADTS sync, layer 0
  if (b[0] === 0xff && (b[1] & 0xe0) === 0xe0) return "MP3"; // MPEG audio frame sync
  return undefined;
}

export async function sniffFile(file: File): Promise<FormatInfo | undefined> {
  try {
    const head = new Uint8Array(await file.slice(0, 64).arrayBuffer());
    const id = sniffBytes(head);
    const format = id ? formatById(id) : undefined;
    return format?.input ? format : undefined;
  } catch {
    return undefined;
  }
}
