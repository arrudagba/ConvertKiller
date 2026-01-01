/**
 * Web Worker: Converter Worker
 * Receives conversion jobs and processes them using WASM modules.
 * 
 * This worker runs in isolation and handles the heavy lifting of file conversion.
 * Implements lazy loading of WASM modules per category to optimize memory usage.
 */

type ConversionCategory = "image" | "audio" | "video" | "document";

interface ConversionMessage {
  type?: "CONVERT" | "CANCEL";
  id: string;
  source?: string;
  target?: string;
  buffer?: ArrayBuffer;
}

interface ConversionResult {
  id: string;
  result?: Uint8Array;
  error?: string;
}

interface WasmModule {
  convert: (input: Uint8Array, source: string, target: string) => Uint8Array;
}

// Category detection
const FORMAT_CATEGORIES: Record<string, ConversionCategory> = {
  PNG: "image", JPG: "image", JPEG: "image", WEBP: "image", BMP: "image",
  TIFF: "image", GIF: "image", SVG: "image", ICO: "image",
  MP4: "video", WEBM: "video", MKV: "video", MOV: "video", AVI: "video", MPEG: "video",
  MP3: "audio", WAV: "audio", FLAC: "audio", OGG: "audio", OPUS: "audio", AAC: "audio", M4A: "audio",
  TXT: "document", MD: "document", HTML: "document",
};

// WASM module cache
const wasmModules = new Map<ConversionCategory, WasmModule>();

// Active jobs (for cancellation)
const activeJobs = new Set<string>();

/**
 * Detects the category of a conversion based on source format.
 */
function getConversionCategory(format: string): ConversionCategory {
  const category = FORMAT_CATEGORIES[format.toUpperCase()];
  if (!category) {
    throw new Error(`Unsupported format: ${format}`);
  }
  return category;
}

/**
 * Lazy loads the appropriate WASM module for a given category.
 * Modules are cached after first load.
 */
async function loadWasmModule(category: ConversionCategory): Promise<WasmModule> {
  // Check cache first
  if (wasmModules.has(category)) {
    return wasmModules.get(category)!;
  }

  console.log(`[Worker] Loading WASM module for category: ${category}`);

  try {
    // Dynamic import based on category
    // Using URL constructor for Next.js compatibility
    let module: WasmModule;

    switch (category) {
      case "image":
      case "audio": {
        // Load unified WASM module that handles both image and audio
        const wasmUrl = new URL(
          '/wasm/wasm_bindings.js',
          self.location.origin
        ).toString();
        
        const wasmModule = await import(/* webpackIgnore: true */ wasmUrl);
        
        // Initialize WASM
        await wasmModule.default();

        module = {
          convert: (input: Uint8Array, source: string, target: string) => {
            console.log(`[Worker] ${category} conversion: ${source} → ${target}`);
            
            try {
              const convertFn = category === "image" 
                ? wasmModule.convert_image 
                : wasmModule.convert_audio;
              
              const result = convertFn(input, source, target);
              return result;
            } catch (error) {
              throw new Error(`${category} conversion failed: ${error}`);
            }
          },
        };
        break;
      }

      case "video":
        // Video requires FFmpeg WASM - placeholder for future
        module = {
          convert: (input: Uint8Array, source: string, target: string) => {
            throw new Error(
              `Video conversion (${source} → ${target}) not yet implemented. Requires FFmpeg WASM integration.`
            );
          },
        };
        break;

      case "document":
        // Document conversion - placeholder
        module = {
          convert: (input: Uint8Array, source: string, target: string) => {
            throw new Error(
              `Document conversion (${source} → ${target}) not yet implemented.`
            );
          },
        };
        break;

      default:
        throw new Error(`Unsupported category: ${category}`);
    }

    // Cache the loaded module
    wasmModules.set(category, module);
    console.log(`[Worker] WASM module cached for: ${category}`);

    return module;
  } catch (error) {
    console.error(`[Worker] Failed to load WASM module for ${category}:`, error);
    throw new Error(`Failed to load converter for ${category}: ${error}`);
  }
}

/**
 * Performs the actual conversion using the appropriate WASM module.
 */
async function performConversion(
  id: string,
  source: string,
  target: string,
  buffer: ArrayBuffer
): Promise<void> {
  // Check if job was cancelled before starting
  if (!activeJobs.has(id)) {
    console.log(`[Worker] Job ${id} was cancelled before conversion started`);
    return;
  }

  try {
    // Detect category
    const category = getConversionCategory(source);

    // Load appropriate WASM module (lazy + cached)
    const wasmModule = await loadWasmModule(category);

    // Check again after async load
    if (!activeJobs.has(id)) {
      console.log(`[Worker] Job ${id} was cancelled during WASM load`);
      return;
    }

    // Convert buffer to Uint8Array
    const inputArray = new Uint8Array(buffer);

    // Perform conversion
    console.log(`[Worker] Starting conversion for job ${id}: ${source} → ${target}`);
    const result = wasmModule.convert(inputArray, source, target);

    // Check one last time before sending result
    if (!activeJobs.has(id)) {
      console.log(`[Worker] Job ${id} was cancelled during conversion`);
      return;
    }

    // Send result back
    const response: ConversionResult = {
      id,
      result,
    };

    activeJobs.delete(id);
    // DedicatedWorkerGlobalScope.postMessage has different signature
    self.postMessage(response, { transfer: [result.buffer] });
    console.log(`[Worker] Job ${id} completed successfully`);
  } catch (error) {
    activeJobs.delete(id);
    
    // Format user-friendly error message
    let errorMessage = "Unknown conversion error";
    if (error instanceof Error) {
      errorMessage = error.message;
      
      // Make technical errors more user-friendly
      if (errorMessage.includes("not yet implemented")) {
        errorMessage = `${source} to ${target} conversion is not yet available. Coming soon!`;
      } else if (errorMessage.includes("Unsupported format")) {
        errorMessage = `Format "${source}" is not supported. Please use a different file.`;
      } else if (errorMessage.includes("Failed to load")) {
        errorMessage = "Conversion engine failed to load. Please refresh the page and try again.";
      }
    }
    
    const response: ConversionResult = {
      id,
      error: errorMessage,
    };
    self.postMessage(response);
    console.error(`[Worker] Job ${id} failed:`, error);
  }
}

/**
 * Handles cancellation of a job.
 */
function handleCancellation(id: string): void {
  if (activeJobs.has(id)) {
    console.log(`[Worker] Cancelling job ${id}`);
    activeJobs.delete(id);
    // Note: Actual WASM operation cancellation will be implemented
    // when we integrate AbortController with WASM modules
  }
}

// Main message handler
self.onmessage = async (event: MessageEvent<ConversionMessage>) => {
  const message = event.data;

  // Handle cancellation
  if (message.type === "CANCEL") {
    handleCancellation(message.id);
    return;
  }

  // Handle conversion
  const { id, source, target, buffer } = message;

  if (!source || !target || !buffer) {
    self.postMessage({
      id,
      error: "Invalid conversion message: missing required fields",
    });
    return;
  }

  // Register as active job
  activeJobs.add(id);

  // Perform conversion asynchronously
  await performConversion(id, source, target, buffer);
};

// Log when worker is ready
console.log("[Worker] Converter worker initialized and ready");

export {};
