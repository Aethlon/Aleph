/**
 * New-thread background image: read, persist and downscale a picked image so
 * it fits localStorage and stays crisp as a cover background.
 */

export const HOME_BG_STORAGE_KEY = 'haru:home-bg-image';
export const HOME_DITHER_STORAGE_KEY = 'haru:home-dither';
export const HOME_BACKGROUND_CHANGED_EVENT = 'haru:home-background-changed';
const MAX_DIMENSION = 2200;
const JPEG_QUALITY = 0.86;

function notifyHomeBackgroundChanged(): void {
  if (typeof window === 'undefined') return;
  try {
    window.dispatchEvent(new Event(HOME_BACKGROUND_CHANGED_EVENT));
  } catch {
    /* event dispatch is optional */
  }
}

export function readHomeBackground(): string | null {
  try {
    const value = localStorage.getItem(HOME_BG_STORAGE_KEY);
    return value && value.startsWith('data:image/') ? value : null;
  } catch {
    return null;
  }
}

export function saveHomeBackground(dataUrl: string | null): boolean {
  try {
    if (!dataUrl) localStorage.removeItem(HOME_BG_STORAGE_KEY);
    else localStorage.setItem(HOME_BG_STORAGE_KEY, dataUrl);
    notifyHomeBackgroundChanged();
    return true;
  } catch {
    return false;
  }
}

/** Whether the new-thread dither wash is shown. Defaults to on. */
export function readHomeDither(): boolean {
  try {
    return localStorage.getItem(HOME_DITHER_STORAGE_KEY) !== '0';
  } catch {
    return true;
  }
}

export function saveHomeDither(enabled: boolean): void {
  try {
    localStorage.setItem(HOME_DITHER_STORAGE_KEY, enabled ? '1' : '0');
  } catch {
    /* storage is optional */
  }
  notifyHomeBackgroundChanged();
}

function loadImageElement(file: File): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const url = URL.createObjectURL(file);
    const image = new Image();
    image.onload = () => {
      URL.revokeObjectURL(url);
      resolve(image);
    };
    image.onerror = () => {
      URL.revokeObjectURL(url);
      reject(new Error('Could not read that image.'));
    };
    image.src = url;
  });
}

function readAsDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result ?? ''));
    reader.onerror = () => reject(new Error('Could not read that image.'));
    reader.readAsDataURL(file);
  });
}

/** Convert a picked file to a bounded JPEG/PNG data URL. */
export async function imageFileToDataUrl(file: File): Promise<string> {
  if (!file.type.startsWith('image/')) {
    throw new Error('Choose an image file.');
  }
  let source: CanvasImageSource;
  let width = 0;
  let height = 0;
  try {
    if (typeof createImageBitmap === 'function') {
      const bitmap = await createImageBitmap(file);
      source = bitmap;
      width = bitmap.width;
      height = bitmap.height;
    } else {
      const image = await loadImageElement(file);
      source = image;
      width = image.naturalWidth || image.width;
      height = image.naturalHeight || image.height;
    }
  } catch {
    return readAsDataUrl(file);
  }
  if (!width || !height) return readAsDataUrl(file);
  const scale = Math.min(1, MAX_DIMENSION / Math.max(width, height));
  const targetW = Math.max(1, Math.round(width * scale));
  const targetH = Math.max(1, Math.round(height * scale));
  try {
    const canvas = document.createElement('canvas');
    canvas.width = targetW;
    canvas.height = targetH;
    const context = canvas.getContext('2d');
    if (!context) return readAsDataUrl(file);
    context.drawImage(source, 0, 0, targetW, targetH);
    if ('close' in source && typeof (source as ImageBitmap).close === 'function') {
      (source as ImageBitmap).close();
    }
    const dataUrl = canvas.toDataURL('image/jpeg', JPEG_QUALITY);
    return dataUrl.length > 32 ? dataUrl : readAsDataUrl(file);
  } catch {
    return readAsDataUrl(file);
  }
}
