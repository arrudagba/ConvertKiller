export type FileJobStatus = "READY" | "PROCESSING" | "COMPLETED" | "ERROR";

export type FileJob = {
  id: string;
  name: string;
  size: number;
  targetFormat: string;
  status: FileJobStatus;
  file: File;
};
