import { useState } from "react";
import { FileJob } from "@/models/FileJob";

export function useConversionQueue() {
  const [jobs, setJobs] = useState<FileJob[]>([]);

  const addFiles = (fileList: FileList) => {
    const newJobs: FileJob[] = Array.from(fileList).map((file) => ({
      id: `${Date.now()}-${Math.random().toString(36).substring(2, 9)}`,
      name: file.name,
      size: file.size,
      targetFormat: "...",
      status: "READY" as const,
      file,
    }));

    setJobs((prev) => [...prev, ...newJobs]);
  };

  const removeJob = (jobId: string) => {
    setJobs((prev) => prev.filter((job) => job.id !== jobId));
  };

  const updateJobFormat = (jobId: string, format: string) => {
    setJobs((prev) =>
      prev.map((job) =>
        job.id === jobId ? { ...job, targetFormat: format } : job
      )
    );
  };

  const setBulkFormat = (format: string) => {
    setJobs((prev) =>
      prev.map((job) => ({ ...job, targetFormat: format }))
    );
  };

  const clearQueue = () => {
    setJobs([]);
  };

  const getReadyJobs = () => {
    return jobs.filter((job) => job.targetFormat !== "...");
  };

  return {
    jobs,
    addFiles,
    removeJob,
    updateJobFormat,
    setBulkFormat,
    clearQueue,
    getReadyJobs,
  };
}
