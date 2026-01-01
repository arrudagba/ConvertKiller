export type FileJobStatus = "READY" | "PROCESSING" | "DONE" | "ERROR";

export type FileJob = {
  id: string;
  file: File;
  name: string;
  size: number;
  sourceFormat: string;
  targetFormat: string | null;
  status: FileJobStatus;
  error?: string;
  abortController?: AbortController;
  resultBlob?: Blob;
  downloadUrl?: string;
};
