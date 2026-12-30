import { t } from '@/i18n';
import { isRecord, type ResourceItem } from '@/types/protocol';

export const AGENT_PACKAGE_HEADER = 'X-Margatroid-Package';

export interface AgentPackageInfo {
  format: 'margatroid-agent';
  version: 1;
  driver: string;
}

export interface AgentPackageImportResult {
  agent_id: string;
  node_name: string;
}

export interface AgentPackageImportTarget {
  workspace: string;
  nodeName: string;
  alias?: string;
  path?: string;
}

export interface AgentPackageExportTarget {
  workspace: string;
  agentId: string;
}

export class AgentPackageError extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'AgentPackageError';
  }
}

export interface AgentPackageWritable {
  write(chunk: Uint8Array): Promise<void>;
  close(): Promise<void>;
  abort(reason?: unknown): Promise<void>;
}

export interface AgentPackageFileHandle {
  createWritable(): Promise<AgentPackageWritable>;
}

export interface SaveFilePickerOptions {
  suggestedName?: string;
  types?: { description?: string; accept?: Record<string, string[]> }[];
}

export type SaveFilePicker = (options?: SaveFilePickerOptions) => Promise<AgentPackageFileHandle>;

export function agentPackageOrigin(endpoint: string): string | null {
  try {
    const url = new URL(endpoint);
    if (url.protocol === 'ws:') return `http://${url.host}`;
    if (url.protocol === 'wss:') return `https://${url.host}`;
    return null;
  } catch {
    return null;
  }
}

function packageUrl(
  endpoint: string,
  path: string,
  params: Record<string, string | undefined> = {},
): string {
  const origin = agentPackageOrigin(endpoint);
  if (!origin) throw new AgentPackageError(t('Invalid WebSocket endpoint'));
  const query = new URLSearchParams();
  for (const [key, value] of Object.entries(params)) if (value !== undefined) query.set(key, value);
  const suffix = query.toString();
  return `${origin}${path}${suffix ? `?${suffix}` : ''}`;
}

function packageHeaders(withBody: boolean): Record<string, string> {
  return {
    [AGENT_PACKAGE_HEADER]: '1',
    ...(withBody ? { 'Content-Type': 'application/octet-stream' } : {}),
  };
}

async function packageFetch(url: string, init: RequestInit): Promise<Response> {
  try {
    return await fetch(url, init);
  } catch (error) {
    throw new AgentPackageError(
      error instanceof Error ? error.message : t('Agent package request failed'),
    );
  }
}

async function responseError(response: Response): Promise<AgentPackageError> {
  let message = '';
  try {
    const body: unknown = await response.json();
    if (isRecord(body) && typeof body.error === 'string' && body.error) message = body.error;
  } catch {
    // Fall back to the HTTP status when the server response is not JSON.
  }
  return new AgentPackageError(message || t('Agent package request failed ({status})', { status: response.status }));
}

export function parseAgentPackageInfo(value: unknown): AgentPackageInfo | null {
  if (!isRecord(value)) return null;
  if (value.format !== 'margatroid-agent' || value.version !== 1) return null;
  if (typeof value.driver !== 'string' || !value.driver.trim()) return null;
  return { format: 'margatroid-agent', version: 1, driver: value.driver };
}

export function parseAgentPackageImportResult(value: unknown): AgentPackageImportResult | null {
  if (!isRecord(value)) return null;
  if (typeof value.agent_id !== 'string' || !value.agent_id) return null;
  if (typeof value.node_name !== 'string' || !value.node_name) return null;
  return { agent_id: value.agent_id, node_name: value.node_name };
}

export function findAgentPackageDriver(
  resources: readonly ResourceItem[],
  driver: string,
): ResourceItem | null {
  return resources.find((item) => item.tool_path && item.address === driver) ?? null;
}

export function importedAgentStartFailure(error: unknown): string {
  const detail = error instanceof Error ? error.message : String(error);
  return t('Agent imported, but start failed: {detail}', { detail });
}

export function agentPackageFileName(name: string): string {
  const stem = name
    .trim()
    .replace(/\.mga$/iu, '')
    .replace(/[\\/:*?"<>|\p{Cc}]+/gu, '-')
    .replace(/\s+/gu, ' ')
    .replace(/^[\s.-]+|[\s.-]+$/gu, '')
    .trim();
  return `${stem || 'agent'}.mga`;
}

export async function inspectAgentPackage(
  endpoint: string,
  file: File,
): Promise<AgentPackageInfo> {
  const url = packageUrl(endpoint, '/agent-package/inspect');
  const response = await packageFetch(url, {
    method: 'POST',
    headers: packageHeaders(true),
    body: file,
  });
  if (!response.ok) throw await responseError(response);
  let value: unknown;
  try {
    value = await response.json();
  } catch {
    throw new AgentPackageError(t('Agent package inspect response is invalid'));
  }
  const info = parseAgentPackageInfo(value);
  if (!info) throw new AgentPackageError(t('Unsupported agent package'));
  return info;
}

export async function importAgentPackage(
  endpoint: string,
  target: AgentPackageImportTarget,
  file: File,
): Promise<AgentPackageImportResult> {
  const nodeName = target.nodeName.trim();
  if (!nodeName) throw new AgentPackageError(t('Node name is required'));
  const alias = target.alias?.trim();
  const path = target.path?.trim() || '.';
  const url = packageUrl(endpoint, '/agent-package/import', {
    workspace: target.workspace,
    node_name: nodeName,
    ...(alias ? { alias } : {}),
    path,
  });
  const response = await packageFetch(url, {
    method: 'POST',
    headers: packageHeaders(true),
    body: file,
  });
  if (!response.ok) throw await responseError(response);
  let value: unknown;
  try {
    value = await response.json();
  } catch {
    throw new AgentPackageError(t('Agent package import response is invalid'));
  }
  const result = parseAgentPackageImportResult(value);
  if (!result) throw new AgentPackageError(t('Agent package import response is invalid'));
  return result;
}

export async function fetchAgentPackageExport(
  endpoint: string,
  target: AgentPackageExportTarget,
): Promise<Response> {
  const url = packageUrl(endpoint, '/agent-package/export', {
    workspace: target.workspace,
    agent_id: target.agentId,
  });
  const response = await packageFetch(url, {
    method: 'POST',
    headers: packageHeaders(false),
  });
  if (!response.ok) throw await responseError(response);
  return response;
}

function saveFilePicker(): SaveFilePicker | undefined {
  if (typeof window === 'undefined') return undefined;
  const picker = (window as unknown as { showSaveFilePicker?: unknown }).showSaveFilePicker;
  return typeof picker === 'function'
    ? ((picker as SaveFilePicker).bind(window) as SaveFilePicker)
    : undefined;
}

function downloadPackage(blob: Blob, fileName: string) {
  if (typeof document === 'undefined' || typeof URL.createObjectURL !== 'function')
    throw new AgentPackageError(t('File download is unavailable'));
  const href = URL.createObjectURL(blob);
  const link = document.createElement('a');
  link.href = href;
  link.download = fileName;
  link.rel = 'noopener';
  link.style.display = 'none';
  document.body.appendChild(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(href), 0);
}

async function writePackageStream(
  response: Response,
  writable: AgentPackageWritable,
): Promise<void> {
  const body = response.body;
  if (!body) {
    await writable.write(new Uint8Array(await response.arrayBuffer()));
    await writable.close();
    return;
  }
  const reader = body.getReader();
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      if (value && value.length) await writable.write(value);
    }
    await writable.close();
  } catch (error) {
    try {
      await writable.abort(error);
    } catch {
      // Preserve the original write error.
    }
    try {
      await reader.cancel(error);
    } catch {
      // Preserve the original write error.
    }
    throw error;
  }
}

export type AgentPackageSaveResult = 'file' | 'download' | 'cancelled';

export interface ExportAgentPackageOptions extends AgentPackageExportTarget {
  endpoint: string;
  fileName: string;
}

export async function exportAgentPackage(
  options: ExportAgentPackageOptions,
): Promise<AgentPackageSaveResult> {
  let handle: AgentPackageFileHandle | null = null;
  const picker = saveFilePicker();
  if (picker) {
    try {
      handle = await picker({
        suggestedName: options.fileName,
        types: [
          {
            description: t('Margatroid agent package'),
            accept: { 'application/octet-stream': ['.mga'] },
          },
        ],
      });
    } catch (error) {
      if (error && typeof error === 'object' && 'name' in error && error.name === 'AbortError')
        return 'cancelled';
      throw error;
    }
  }
  const response = await fetchAgentPackageExport(options.endpoint, {
    workspace: options.workspace,
    agentId: options.agentId,
  });
  if (handle) {
    const writable = await handle.createWritable();
    await writePackageStream(response, writable);
    return 'file';
  }
  const blob = await response.blob();
  downloadPackage(blob, options.fileName);
  return 'download';
}
