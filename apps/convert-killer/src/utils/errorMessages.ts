/**
 * User-friendly error message generator
 * Converts technical errors into readable messages with helpful suggestions
 */

export function formatUserError(error: string): string {
  const errorLower = error.toLowerCase();

  // Format-specific errors
  if (errorLower.includes("unsupported") || errorLower.includes("unknown format")) {
    return "Format not supported. Check the file type and try a different format.";
  }

  if (errorLower.includes("invalid conversion") || errorLower.includes("same category")) {
    return "Invalid conversion. You can only convert within the same category (e.g., image to image).";
  }

  // File errors
  if (errorLower.includes("failed to decode") || errorLower.includes("corrupt")) {
    return "Failed to read file. The file might be corrupted or in an unexpected format.";
  }

  if (errorLower.includes("too large") || errorLower.includes("size")) {
    return "File too large. Try a smaller file or reduce the quality.";
  }

  // WASM errors
  if (errorLower.includes("wasm") || errorLower.includes("module")) {
    return "Conversion engine failed to load. Try refreshing the page.";
  }

  // Codec errors
  if (errorLower.includes("codec") || errorLower.includes("encode") || errorLower.includes("decoder")) {
    return "Format conversion failed. The file format may not be fully supported.";
  }

  // Memory errors
  if (errorLower.includes("memory") || errorLower.includes("out of")) {
    return "Not enough memory. Try closing other tabs or using a smaller file.";
  }

  // Cancellation
  if (errorLower.includes("cancel") || errorLower.includes("abort")) {
    return "Conversion was cancelled.";
  }

  // Generic fallback with technical details available
  return `Conversion error: ${error}`;
}

export function getErrorSuggestion(sourceFormat: string, targetFormat: string): string {
  // Provide helpful suggestions based on format combination
  const formatPairs: Record<string, string> = {
    "GIF_MP4": "To preserve animation, consider converting GIF to MP4 video format instead.",
    "WAV_MP3": "Converting to MP3 will reduce file size with some quality loss.",
    "PNG_JPG": "Converting to JPG will reduce file size but remove transparency.",
    "JPG_PNG": "Converting to PNG will increase file size but support transparency.",
  };

  const key = `${sourceFormat}_${targetFormat}`;
  return formatPairs[key] || "";
}
