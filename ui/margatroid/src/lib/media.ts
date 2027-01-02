export const IMAGE_TYPES = ['image/png', 'image/jpeg', 'image/gif', 'image/webp'];
export const MEDIA_TYPES = [
  ...IMAGE_TYPES,
  'audio/mpeg',
  'audio/wav',
  'audio/ogg',
  'audio/flac',
  'audio/mp4',
  'video/mp4',
  'video/webm',
  'video/quicktime',
  'application/pdf',
];
export const MAX_ITEMS = 8;
export const MAX_BASE64_BYTES = 10 * 1024 * 1024;
export const MAX_DECODED_BYTES = 20 * 1024 * 1024;

// Standard padded Base64 is ASCII. Count bytes without decoding a second copy.
export function decodedSize(data: string): number {
  return (data.length / 4) * 3 - (data.endsWith('==') ? 2 : data.endsWith('=') ? 1 : 0);
}

export function validMedia(type: unknown, data: unknown): boolean {
  return (
    typeof type === 'string' &&
    MEDIA_TYPES.includes(type) &&
    typeof data === 'string' &&
    data.length > 0 &&
    data.length % 4 === 0 &&
    /^[A-Za-z0-9+/]+={0,2}$/.test(data)
  );
}

// A small header suffices for format selection; never trust a filename as an image.
export function rawMediaType(bytes: Uint8Array, file: File): string | null {
  const header = String.fromCharCode(...bytes.subarray(0, 64));
  if (header.startsWith('%PDF-')) return 'application/pdf';
  if (header.startsWith('RIFF') && header.startsWith('WAVE', 8)) return 'audio/wav';
  if (header.startsWith('OggS')) return 'audio/ogg';
  if (header.startsWith('fLaC')) return 'audio/flac';
  if (header.startsWith('ID3') || (bytes[0] === 255 && (bytes[1] ?? 0) >= 0xe0))
    return 'audio/mpeg';
  if (
    header.startsWith('\x1a\x45\xdf\xa3') &&
    (header.includes('webm') || file.type === 'video/webm' || /\.webm$/i.test(file.name))
  )
    return 'video/webm';

  // ISO BMFF brands are not exhaustive. Use the extension/MIME to distinguish
  // shared containers, but never accept an extension without an actual atom.
  const atom = header.slice(4, 8);
  const mov = /\.mov$/i.test(file.name) || file.type === 'video/quicktime';
  if (atom === 'ftyp') {
    const brand = header.slice(8, 12);
    if (mov || brand === 'qt  ') return 'video/quicktime';
    if (brand === 'M4A ' || /\.m4a$/i.test(file.name) || file.type === 'audio/mp4')
      return 'audio/mp4';
    if (
      /\.mp4$/i.test(file.name) ||
      file.type === 'video/mp4' ||
      /^(iso[0-9m]|mp4[12]|M4V |avc1|dash)$/.test(brand)
    )
      return 'video/mp4';
  }
  if (mov && ['moov', 'mdat', 'wide', 'free'].includes(atom)) return 'video/quicktime';
  return null;
}

// Clipboard implementations may expose only items. Prefer files, avoiding
// duplicate attachments when the same file appears in both collections.
export function transferFiles(transfer: DataTransfer | null): File[] {
  if (!transfer) return [];
  if (transfer.files?.length) return Array.from(transfer.files);
  return Array.from(transfer.items ?? [])
    .filter((item) => item.kind === 'file')
    .map((item) => item.getAsFile())
    .filter((file): file is File => file !== null);
}
