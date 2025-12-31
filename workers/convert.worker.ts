// Web Worker: receives an ArrayBuffer (file bytes), passes to WASM, returns a Blob.
// Purpose: keep the worker minimal and free of Node APIs so it runs in browsers.

self.addEventListener('message', async (event) => {
  const data = event.data;
  if (!(data instanceof ArrayBuffer)) {
    self.postMessage({ error: 'Expected ArrayBuffer' });
    return;
  }

  try {
    // Placeholder behavior: in a real build, fetch the generated wasm artifact
    // and call exported conversion functions. Here we echo input back.
    // Example (when bindings are generated to public/wasm/bindings_bg.wasm):
    // const resp = await fetch('/wasm/bindings_bg.wasm');
    // const wasmBytes = await resp.arrayBuffer();
    // const { instance } = await WebAssembly.instantiate(wasmBytes, {});
    // (call into instance.exports...)

    const blob = new Blob([data], { type: 'application/octet-stream' });
    self.postMessage({ blob }, [blob]);
  } catch (err) {
    self.postMessage({ error: String(err) });
  }
});

export {};
