export interface MarkdownResourceContext {
  /** Full Workspace Address, e.g. workspace:local/demo:latest. */
  workspace?: string;
  /** Current daemon WebSocket endpoint; ws/wss determines http/https. */
  endpoint?: string;
  /** Directory containing the Markdown source, relative to the workspace root. */
  baseDir?: string;
}

const percentRun = /(?:%[0-9A-Fa-f]{2})+/gu;

// Marked percent-encodes spaces and non-ASCII URL characters before the
// DOMPurify hook sees them. Decode each URL segment once so the HTTP route
// receives one valid encoding rather than a doubly encoded path.
function decodeSegment(segment: string): string {
  return segment.replace(percentRun, (run) => {
    try {
      return decodeURIComponent(run);
    } catch {
      return run;
    }
  });
}

function addSegment(raw: string, normalized: string[], decode: boolean): boolean {
  if (!raw) return true;
  const part = decode ? decodeSegment(raw) : raw;
  if (!part || part === '.') return true;
  if (part === '..') {
    if (!normalized.length) return false;
    normalized.pop();
    return true;
  }
  // Keep encoded path separators and control characters out of a segment so
  // normalization and the server-side path boundary stay aligned.
  if (part.includes('/') || part.includes('\\') || part.includes('\0')) return false;
  normalized.push(encodeURIComponent(part));
  return true;
}

/**
 * Resolve a Markdown resource URL against a Workspace's HTTP file route:
 * /{encodeURIComponent(workspace.address)}/{relative path}.
 */
export function workspaceFileUrl(
  value: string,
  context: MarkdownResourceContext,
): string | undefined {
  if (!value || value.startsWith('#') || value.startsWith('/') || value.startsWith('//'))
    return undefined;
  if (/^[a-z][a-z0-9+.-]*:/i.test(value)) return undefined;
  if (!context.workspace || !context.endpoint) return undefined;
  if (value.includes('\\')) return undefined;

  const separator = value.search(/[?#]/u);
  const pathPart = separator < 0 ? value : value.slice(0, separator);
  const suffix = separator < 0 ? '' : value.slice(separator);
  if (!pathPart) return undefined;

  const normalized: string[] = [];
  for (const part of (context.baseDir ?? '').split('/')) {
    if (!addSegment(part, normalized, false)) return undefined;
  }
  for (const part of pathPart.split('/')) {
    if (!addSegment(part, normalized, true)) return undefined;
  }
  if (!normalized.length) return undefined;

  let url: URL;
  try {
    url = new URL(context.endpoint);
  } catch {
    return undefined;
  }
  const origin = `${url.protocol === 'wss:' ? 'https:' : 'http:'}//${url.host}`;
  return `${origin}/${encodeURIComponent(context.workspace)}/${normalized.join('/')}${suffix}`;
}

/** File links request an attachment even when the daemon is on another origin.
 * Keep the URL used for inline images and the original search encoding intact. */
export function workspaceDownloadUrl(fileUrl: string): string {
  const url = new URL(fileUrl);
  url.search += `${url.search ? '&' : '?'}download=1`;
  return url.href;
}
