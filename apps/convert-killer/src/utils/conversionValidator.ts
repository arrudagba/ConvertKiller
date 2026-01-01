/**
 * Conversion Validator
 * Verifies if a source → target conversion is valid and supported.
 */

type ConversionCategory = "image" | "audio" | "video" | "document";

const FORMAT_CATEGORIES: Record<string, ConversionCategory> = {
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
 * Checks if a conversion from source to target format is valid.
 * Conversions are valid within the same category (image→image, audio→audio, etc.).
 */
export function isValidConversion(
  sourceFormat: string,
  targetFormat: string
): boolean {
  const source = sourceFormat.toUpperCase();
  const target = targetFormat.toUpperCase();

  // Same format = no conversion needed
  if (source === target) {
    return false;
  }

  const sourceCategory = FORMAT_CATEGORIES[source];
  const targetCategory = FORMAT_CATEGORIES[target];

  // Both formats must be supported
  if (!sourceCategory || !targetCategory) {
    return false;
  }

  // Must be in the same category
  return sourceCategory === targetCategory;
}

/**
 * Returns the category of a format (image, audio, video, document).
 */
export function getFormatCategory(
  format: string
): ConversionCategory | null {
  return FORMAT_CATEGORIES[format.toUpperCase()] || null;
}

/**
 * Returns all supported formats.
 */
export function getSupportedFormats(): string[] {
  return Object.keys(FORMAT_CATEGORIES);
}

/**
 * Returns all formats in a specific category.
 */
export function getFormatsByCategory(
  category: ConversionCategory
): string[] {
  return Object.entries(FORMAT_CATEGORIES)
    .filter(([_, cat]) => cat === category)
    .map(([format]) => format);
}
