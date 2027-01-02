import { t } from '@/i18n';
import { randomId } from '@/lib/id';
import type { Media } from '@/types/protocol';
import { originalImages } from './imagePreference';
import {
  IMAGE_TYPES,
  MEDIA_TYPES,
  MAX_ITEMS,
  MAX_BASE64_BYTES,
  MAX_DECODED_BYTES,
  decodedSize,
  rawMediaType,
  validMedia,
} from './media';

export const MAX_IMAGE_DIMENSION = 1280;
export const IMAGE_QUALITY = 0.8;
export const IMAGE_TARGET_BYTES = 307200;
const rawExtensions = ['.mp3', '.wav', '.ogg', '.flac', '.m4a', '.mp4', '.webm', '.mov', '.pdf'];
export const MEDIA_ACCEPT = [...MEDIA_TYPES, ...rawExtensions].join(',');

export interface DraftMedia extends Media {
  id: string;
  name: string;
  size: number;
}

export function imageMediaType(bytes: Uint8Array): string | null {
  const at = (offset: number, values: number[]) =>
    values.every((value, index) => bytes[offset + index] === value);
  if (at(0, [137, 80, 78, 71, 13, 10, 26, 10])) return 'image/png';
  if (at(0, [255, 216, 255])) return 'image/jpeg';
  if (at(0, [71, 73, 70, 56]) && (bytes[4] === 55 || bytes[4] === 57) && bytes[5] === 97)
    return 'image/gif';
  if (at(0, [82, 73, 70, 70]) && at(8, [87, 69, 66, 80])) return 'image/webp';
  return null;
}

function checkCount(count: number) {
  if (count > MAX_ITEMS) throw new Error(t('Maximum 8 attachments per message'));
}

function checkItemSize(encodedBytes: number) {
  if (encodedBytes > MAX_BASE64_BYTES)
    throw new Error(t('Each attachment must be at most 10 MiB in Base64'));
}

function checkTotal(bytes: number) {
  if (bytes > MAX_DECODED_BYTES)
    throw new Error(t('Attachments must total at most 20 MiB decoded per message'));
}

function checkRawSize(bytes: number, existing = 0) {
  checkItemSize(4 * Math.ceil(bytes / 3));
  checkTotal(existing + bytes);
}

interface DecodedImage {
  source: CanvasImageSource;
  width: number;
  height: number;
  close: () => void;
}

async function decodeImage(file: File): Promise<DecodedImage> {
  if (typeof createImageBitmap === 'function') {
    try {
      const bitmap = await createImageBitmap(file);
      return {
        source: bitmap,
        width: bitmap.width,
        height: bitmap.height,
        close: () => bitmap.close(),
      };
    } catch {
      // Some browsers reject large/oddly encoded files in createImageBitmap
      // while the ordinary <img> decoder can still decode them.
    }
  }
  const url = URL.createObjectURL(file);
  const image = new Image();
  try {
    await new Promise<void>((resolve, reject) => {
      image.onload = () => resolve();
      image.onerror = () => reject(new Error(t('Image could not be decoded')));
      image.src = url;
    });
    return {
      source: image,
      width: image.naturalWidth,
      height: image.naturalHeight,
      close: () => URL.revokeObjectURL(url),
    };
  } catch (error) {
    URL.revokeObjectURL(url);
    throw error;
  }
}

function scaledSize(width: number, height: number, maxDimension: number) {
  const scale = Math.min(1, maxDimension / width, maxDimension / height);
  return {
    width: Math.max(1, Math.round(width * scale)),
    height: Math.max(1, Math.round(height * scale)),
  };
}

function draw(source: CanvasImageSource, width: number, height: number): HTMLCanvasElement {
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  const context = canvas.getContext('2d', { alpha: true });
  if (!context) throw new Error(t('Image canvas is unavailable'));
  context.drawImage(source, 0, 0, width, height);
  return canvas;
}

function hasTransparency(canvas: HTMLCanvasElement): boolean {
  const context = canvas.getContext('2d', { alpha: true });
  if (!context) return false;
  const data = context.getImageData(0, 0, canvas.width, canvas.height).data;
  for (let index = 3; index < data.length; index += 4) {
    if (data[index]! < 255) return true;
  }
  return false;
}

function encode(canvas: HTMLCanvasElement, type: string, quality: number): Promise<Blob> {
  return new Promise((resolve, reject) => {
    canvas.toBlob(
      (blob) => (blob ? resolve(blob) : reject(new Error(t('Image encoding failed')))),
      type,
      quality,
    );
  });
}

async function attachment(file: File, blob: Blob, media_type: string): Promise<DraftMedia> {
  checkRawSize(blob.size);
  const bytes = new Uint8Array(await blob.arrayBuffer());
  let binary = '';
  for (let index = 0; index < bytes.length; index += 32768)
    binary += String.fromCharCode(...bytes.subarray(index, index + 32768));
  const data = btoa(binary);
  checkItemSize(data.length);
  if (!data) throw new Error(t('Empty attachment'));
  return { id: randomId(), name: file.name, media_type, size: bytes.length, data };
}

// Only compressed images may exceed the raw budget. Inspect a bounded header
// before reading the full file when the browser cannot identify its type.
export async function importMedia(
  file: File,
  original = originalImages(),
  existing = 0,
): Promise<DraftMedia> {
  if (!file.size) throw new Error(t('Empty attachment'));
  const name = file.name.toLowerCase();
  const raw = MEDIA_TYPES.includes(file.type) && !IMAGE_TYPES.includes(file.type);
  if (original || raw || (!file.type && rawExtensions.some((ext) => name.endsWith(ext)))) {
    checkRawSize(file.size, existing);
  }
  const head = new Uint8Array(await file.slice(0, 64).arrayBuffer());
  const imageType = imageMediaType(head);
  if (!imageType || original) {
    const type = imageType ?? rawMediaType(head, file);
    if (!type)
      throw new Error(
        t('Use PNG, JPEG, GIF or WebP images, MP3, WAV, OGG, FLAC, M4A, MP4, WebM, MOV or PDF'),
      );
    checkRawSize(file.size, existing);
    return attachment(file, file, type);
  }
  return compressImage(file);
}

/**
 * Mirrors the read_file image preview policy: decode the actual source, never reject
 * solely for its original byte size, cap the long edge, preserve transparency
 * when it exists, and shrink until the preview fits the target byte budget.
 */
async function compressImage(file: File): Promise<DraftMedia> {
  const decoded = await decodeImage(file);
  try {
    const initial = scaledSize(decoded.width, decoded.height, MAX_IMAGE_DIMENSION);
    let width = initial.width;
    let height = initial.height;
    for (let attempt = 0; attempt < 8; attempt += 1) {
      const canvas = draw(decoded.source, width, height);
      const transparent = hasTransparency(canvas);
      const type = transparent ? 'image/webp' : 'image/jpeg';
      const qualities = transparent ? [0.9, 0.8, 0.7] : [IMAGE_QUALITY, 0.7, 0.6];
      let smallest: Blob | null = null;
      for (const quality of qualities) {
        const blob = await encode(canvas, type, quality);
        if (!smallest || blob.size < smallest.size) smallest = blob;
        if (blob.size <= IMAGE_TARGET_BYTES) {
          // A browser may fall back to another encoder when the requested
          // WebP/JPEG type is unavailable. Trust the returned MIME type.
          const mediaType = blob.type || type;
          if (!IMAGE_TYPES.includes(mediaType))
            throw new Error(t('Image encoding produced an unsupported format'));
          return attachment(file, blob, mediaType);
        }
      }
      if (width === 1 && height === 1)
        throw new Error(t('Image cannot fit the preview size limit'));
      const ratio = Math.max(
        0.5,
        Math.min(
          0.9,
          Math.sqrt(IMAGE_TARGET_BYTES / (smallest?.size ?? IMAGE_TARGET_BYTES)) * 0.95,
        ),
      );
      width = Math.max(1, Math.floor(width * ratio));
      height = Math.max(1, Math.floor(height * ratio));
    }
    throw new Error(t('Image cannot fit the preview size limit'));
  } finally {
    decoded.close();
  }
}

// Import atomically, with one preference snapshot for the entire selection.
export async function importAttachments(files: File[], draft: DraftMedia[]): Promise<DraftMedia[]> {
  checkCount(draft.length + files.length);
  const original = originalImages();
  let total = draft.reduce((sum, item) => sum + item.size, 0);
  const imported: DraftMedia[] = [];
  for (const file of files) {
    const item = await importMedia(file, original, total);
    total += item.size;
    checkTotal(total);
    imported.push(item);
  }
  return imported;
}

export function wireMedia(items: Media[]): Media[] {
  checkCount(items.length);
  let total = 0;
  return items.map(({ media_type, data }) => {
    checkItemSize(data.length);
    if (!validMedia(media_type, data)) throw new Error(t('Invalid attachment'));
    total += decodedSize(data);
    checkTotal(total);
    return { media_type, data };
  });
}
