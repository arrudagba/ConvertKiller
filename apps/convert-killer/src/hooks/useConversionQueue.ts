import { useState, useEffect, useRef } from "react";
import { FileJob, FileJobStatus } from "@/models/FileJob";

const MAX_CONCURRENT_JOBS = 2;

function extractFileExtension(filename: string): string {
  const parts = filename.split(".");
  return parts.length > 1 ? parts.pop()!.toUpperCase() : "UNKNOWN";
}

export function useConversionQueue() {
  const [jobs, setJobs] = useState<FileJob[]>([]);
  const [isProcessing, setIsProcessing] = useState(false);
  const workerRef = useRef<Worker | null>(null);
  const processingCountRef = useRef(0);
  const isProcessingRef = useRef(false);
  const cancelledJobsRef = useRef<Set<string>>(new Set());

  // Initialize Web Worker
  useEffect(() => {
    workerRef.current = new Worker(
      new URL("../workers/converter.worker.ts", import.meta.url),
      { type: "module" }
    );

    workerRef.current.onmessage = (event) => {
      const { id, result, error } = event.data;

      // Ignore cancelled jobs
      if (cancelledJobsRef.current.has(id)) {
        cancelledJobsRef.current.delete(id);
        processingCountRef.current--;
        processNextJob();
        return;
      }

      setJobs((prev) => {
        const updated = prev.map((job) => {
          if (job.id === id) {
            if (error) {
              return { ...job, status: "ERROR" as const, error };
            }
            // Store result blob and create download URL
            if (result) {
              const blob = new Blob([result], { type: "application/octet-stream" });
              const url = URL.createObjectURL(blob);
              return { ...job, status: "DONE" as const, resultBlob: blob, downloadUrl: url };
            }
            return { ...job, status: "DONE" as const };
          }
          return job;
        });

        // Check if all jobs are done or errored
        const hasActiveJobs = updated.some(
          (job) => job.status === "READY" || job.status === "PROCESSING"
        );
        if (!hasActiveJobs) {
          isProcessingRef.current = false;
          setIsProcessing(false);
        }

        return updated;
      });

      processingCountRef.current--;
      processNextJob();
    };

    return () => {
      // Cleanup: revoke all download URLs
      setJobs((prev) => {
        prev.forEach((job) => {
          if (job.downloadUrl) {
            URL.revokeObjectURL(job.downloadUrl);
          }
        });
        return prev;
      });
      workerRef.current?.terminate();
    };
  }, []);

  const addFiles = (fileList: FileList) => {
    const newJobs: FileJob[] = Array.from(fileList).map((file) => ({
      id: `${Date.now()}-${Math.random().toString(36).substring(2, 9)}`,
      file,
      name: file.name,
      size: file.size,
      sourceFormat: extractFileExtension(file.name),
      targetFormat: null,
      status: "READY" as const,
    }));

    setJobs((prev) => [...prev, ...newJobs]);
  };

  const removeJob = (jobId: string) => {
    setJobs((prev) => {
      const job = prev.find((j) => j.id === jobId);
      // Cleanup download URL before removing
      if (job?.downloadUrl) {
        URL.revokeObjectURL(job.downloadUrl);
      }
      return prev.filter((j) => j.id !== jobId);
    });
  };

  const updateJobFormat = (jobId: string, format: string) => {
    setJobs((prev) =>
      prev.map((job) => {
        if (job.id === jobId) {
          // Reset status to READY if changing format of a completed/errored job
          const newStatus = (job.status === "DONE" || job.status === "ERROR") 
            ? "READY" as const
            : job.status;
          
          // Clear previous error and download URL if reconverting
          const updates: Partial<FileJob> = {
            targetFormat: format,
            status: newStatus,
          };
          
          if (job.status === "DONE" || job.status === "ERROR") {
            updates.error = undefined;
            if (job.downloadUrl) {
              URL.revokeObjectURL(job.downloadUrl);
              updates.downloadUrl = undefined;
              updates.resultBlob = undefined;
            }
          }
          
          return { ...job, ...updates };
        }
        return job;
      })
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
    return jobs.filter(
      (job) => job.status === "READY" && job.targetFormat !== null
    );
  };

  const processNextJob = () => {
    if (!workerRef.current) return;

    const nextJob = jobs.find(
      (job) => job.status === "READY" && job.targetFormat !== null
    );

    if (
      nextJob &&
      processingCountRef.current < MAX_CONCURRENT_JOBS
    ) {
      processingCountRef.current++;

      setJobs((prev) =>
        prev.map((job) =>
          job.id === nextJob.id ? { ...job, status: "PROCESSING" } : job
        )
      );

      // Read file and send to worker
      const reader = new FileReader();
      reader.onload = () => {
        const buffer = reader.result as ArrayBuffer;
        workerRef.current!.postMessage(
          {
            id: nextJob.id,
            source: nextJob.sourceFormat,
            target: nextJob.targetFormat!,
            buffer,
          },
          [buffer] // Transfer ownership
        );
      };
      reader.readAsArrayBuffer(nextJob.file);
    }
  };

  const startConversion = () => {
    // Prevent re-entrancy
    if (isProcessingRef.current) return;
    
    isProcessingRef.current = true;
    setIsProcessing(true);
    processNextJob();
  };

  const cancelJob = (jobId: string) => {
    // Add to cancelled set
    cancelledJobsRef.current.add(jobId);

    // Notify worker to cancel
    if (workerRef.current) {
      workerRef.current.postMessage({ type: "CANCEL", id: jobId });
    }

    setJobs((prev) =>
      prev.map((job) =>
        job.id === jobId && job.status === "PROCESSING"
          ? { ...job, status: "ERROR", error: "Cancelled by user" }
          : job
      )
    );
  };

  // Auto-process next job when state changes
  useEffect(() => {
    if (isProcessing) {
      processNextJob();
    }
    
    // Auto-start processing if there are ready jobs but not currently processing
    const hasReadyJobs = jobs.some(
      (job) => job.status === "READY" && job.targetFormat !== null
    );
    if (hasReadyJobs && !isProcessing && !isProcessingRef.current) {
      isProcessingRef.current = true;
      setIsProcessing(true);
      processNextJob();
    }
  }, [jobs, isProcessing]);

  return {
    jobs,
    isProcessing,
    addFiles,
    removeJob,
    updateJobFormat,
    setBulkFormat,
    clearQueue,
    getReadyJobs,
    startConversion,
    cancelJob,
  };
}
