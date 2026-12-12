export type ErrorCode = "UNSUPPORTED" | "DECODE" | "ENCODE" | "TOO_LARGE" | "OUT_OF_MEMORY" | "READ" | "INTERNAL";

export interface JobError {
  code: ErrorCode;
  /** Short explanation for the user. */
  message: string;
  /** Technical detail, shown on demand. */
  detail?: string;
}

const CODES = new Set<ErrorCode>(["UNSUPPORTED", "DECODE", "ENCODE", "TOO_LARGE", "OUT_OF_MEMORY", "READ", "INTERNAL"]);

export function isErrorCode(value: string): value is ErrorCode {
  return CODES.has(value as ErrorCode);
}

export function describeError(code: ErrorCode, source: string, target: string, detail?: string): JobError {
  const messages: Record<ErrorCode, string> = {
    UNSUPPORTED: `This ${source} file uses a codec or feature that isn't supported yet.`,
    DECODE: `This file couldn't be read. It may be damaged or not actually a ${source} file.`,
    ENCODE: `The file was read but couldn't be saved as ${target}.`,
    TOO_LARGE: "This file is too large to convert in the browser.",
    OUT_OF_MEMORY: "The browser ran out of memory. Close other tabs or try a smaller file.",
    READ: "The file couldn't be read from your disk. It may have been moved or deleted.",
    INTERNAL: "Something went wrong during the conversion.",
  };
  // The engine words these reasons for people ("TOML needs a table at the top level",
  // "GIFs are limited to 60 seconds of video"); they say more than the generic sentence.
  const reason = detail?.trim().replace(/\.$/, "");
  if ((code === "UNSUPPORTED" || code === "TOO_LARGE") && reason && reason.length <= 120) {
    const sentence = reason.charAt(0).toUpperCase() + reason.slice(1);
    return { code, message: `${sentence}.`, detail };
  }
  return { code, message: messages[code], detail };
}
