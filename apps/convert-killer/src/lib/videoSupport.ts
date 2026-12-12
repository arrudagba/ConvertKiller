import { setVideoOutputs } from "@/config/formats";

const probe = async (codec: string) => {
  try {
    const { supported } = await VideoEncoder.isConfigSupported({
      codec,
      width: 1280,
      height: 720,
      bitrate: 2_000_000,
      framerate: 30,
    });
    return supported === true;
  } catch {
    return false;
  }
};

/**
 * Finds the video formats this browser can write: each needs an encoder for one of the
 * codecs its container holds. Without WebCodecs, no video output is offered (the audio
 * track and GIF still need decoders, checked when converting).
 */
async function detect(): Promise<string[]> {
  if (typeof VideoEncoder === "undefined" || typeof VideoDecoder === "undefined") return [];
  const [avc, hevc, vp9, av1, vp8] = await Promise.all(
    ["avc1.42001f", "hev1.1.6.L93.B0", "vp09.00.10.08", "av01.0.04M.08", "vp8"].map(probe),
  );
  const outputs: string[] = [];
  if (avc || hevc || vp9 || av1) outputs.push("MP4", "MOV", "MKV");
  if (vp9 || av1 || vp8) outputs.push("WEBM");
  return outputs;
}

let ready: Promise<void> | null = null;

/** Resolves once the video outputs are known; safe to call repeatedly. */
export function videoSupportReady(): Promise<void> {
  ready ??= detect()
    .catch(() => [])
    .then((outputs) => setVideoOutputs(outputs));
  return ready;
}
