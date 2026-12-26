export interface PreviewImage {
  src: string;
  alt: string;
}

export interface ImageViewport {
  width: number;
  height: number;
}

const positive = (value: unknown): value is number =>
  typeof value === 'number' && Number.isFinite(value) && value > 0;

/**
 * Fit an image inside the preview viewport without cropping. The scale is
 * proportional and may enlarge small images such as inline icons.
 */
export function fitImagePreview(
  natural: ImageViewport,
  viewport: ImageViewport,
  horizontalMargin = 32,
  verticalMargin = 88,
): ImageViewport | null {
  if (!positive(natural.width) || !positive(natural.height)) return null;
  if (!positive(viewport.width) || !positive(viewport.height)) return null;
  const maxWidth = Math.max(1, viewport.width - horizontalMargin);
  const maxHeight = Math.max(1, viewport.height - verticalMargin);
  const scale = Math.min(maxWidth / natural.width, maxHeight / natural.height);
  return {
    width: Math.max(1, Math.round(natural.width * scale)),
    height: Math.max(1, Math.round(natural.height * scale)),
  };
}

interface PreviewImageElement {
  currentSrc?: unknown;
  src?: unknown;
  getAttribute?: unknown;
}

/**
 * Find the clicked image inside the transcript row and return its original
 * source and alt text. Non-image clicks return null so links stay untouched.
 */
export function previewImageFromTarget(target: unknown): PreviewImage | null {
  if (!target || typeof target !== 'object') return null;
  const closest = (target as { closest?: unknown }).closest;
  if (typeof closest !== 'function') return null;
  const image = (closest as (selector: string) => unknown).call(target, 'img');
  if (!image || typeof image !== 'object') return null;
  const element = image as PreviewImageElement;
  const readAttribute =
    typeof element.getAttribute === 'function'
      ? (element.getAttribute as (name: string) => unknown).bind(element)
      : null;
  const attribute = (name: string) => {
    const value = readAttribute?.(name);
    return typeof value === 'string' ? value : '';
  };
  const src =
    (typeof element.currentSrc === 'string' && element.currentSrc) ||
    (typeof element.src === 'string' && element.src) ||
    attribute('src');
  if (!src) return null;
  return { src, alt: attribute('alt') };
}
