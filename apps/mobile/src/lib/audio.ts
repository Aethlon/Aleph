import type { AudioStreamBuffer } from 'expo-audio';

const B64_CHARS =
  'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';

export function bytesToBase64(bytes: Uint8Array): string {
  let out = '';
  const len = bytes.length;
  for (let i = 0; i < len; i += 3) {
    const a = bytes[i]!;
    const b = i + 1 < len ? bytes[i + 1]! : 0;
    const c = i + 2 < len ? bytes[i + 2]! : 0;
    const triple = (a << 16) | (b << 8) | c;
    out += B64_CHARS[(triple >> 18) & 63]!;
    out += B64_CHARS[(triple >> 12) & 63]!;
    out += i + 1 < len ? B64_CHARS[(triple >> 6) & 63]! : '=';
    out += i + 2 < len ? B64_CHARS[triple & 63]! : '=';
  }
  return out;
}

export function arrayBufferToBase64(buffer: ArrayBuffer): string {
  return bytesToBase64(new Uint8Array(buffer));
}

/**
 * Encodes captured PCM16 (`int16`) audio frames into a standard RIFF/WAV file
 * accepted directly by HARU Desktop `POST /api/v1/dictate`.
 */
export function encodePcmWavBase64(
  chunks: AudioStreamBuffer[],
  fallbackSampleRate = 16000,
  fallbackChannels = 1
): { base64: string; sampleRate: number; byteLength: number } {
  let totalDataBytes = 0;
  for (const chunk of chunks) {
    totalDataBytes += chunk.data.byteLength;
  }

  const sampleRate = chunks[0]?.sampleRate || fallbackSampleRate;
  const channels = chunks[0]?.channels || fallbackChannels;
  const bitsPerSample = 16;
  const byteRate = sampleRate * channels * (bitsPerSample / 8);
  const blockAlign = channels * (bitsPerSample / 8);

  const wav = new Uint8Array(44 + totalDataBytes);
  const view = new DataView(wav.buffer);

  // "RIFF" chunk descriptor
  wav.set([0x52, 0x49, 0x46, 0x46], 0);
  view.setUint32(4, 36 + totalDataBytes, true);
  // "WAVE"
  wav.set([0x57, 0x41, 0x56, 0x45], 8);
  // "fmt " sub-chunk
  wav.set([0x66, 0x6d, 0x74, 0x20], 12);
  view.setUint32(16, 16, true); // PCM sub-chunk size
  view.setUint16(20, 1, true); // PCM format = 1
  view.setUint16(22, channels, true);
  view.setUint32(24, sampleRate, true);
  view.setUint32(28, byteRate, true);
  view.setUint16(32, blockAlign, true);
  view.setUint16(34, bitsPerSample, true);
  // "data" sub-chunk
  wav.set([0x64, 0x61, 0x74, 0x61], 36);
  view.setUint32(40, totalDataBytes, true);

  let offset = 44;
  for (const chunk of chunks) {
    const slice = new Uint8Array(chunk.data);
    wav.set(slice, offset);
    offset += slice.byteLength;
  }

  return {
    base64: bytesToBase64(wav),
    sampleRate,
    byteLength: wav.byteLength,
  };
}
