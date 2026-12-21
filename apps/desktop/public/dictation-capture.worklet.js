/* global AudioWorkletProcessor, registerProcessor */

/**
 * Same-origin AudioWorklet module.
 *
 * This is served as a Vite public asset with a real `.js` URL so the packaged
 * Tauri CSP (`script-src 'self'`) accepts it. Do not turn this back into a blob:
 * WebView2 rejects blob module scripts under the production CSP.
 */
class HaruDictationCapture extends AudioWorkletProcessor {
  process(inputs) {
    const channel = inputs[0] && inputs[0][0];
    if (channel) this.port.postMessage(channel.slice(0));
    return true;
  }
}

registerProcessor('haru-dictation-capture', HaruDictationCapture);
