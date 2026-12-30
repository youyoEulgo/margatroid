import { t } from '@/i18n';
import { isRecord, type ToolCall } from '@/types/protocol';
import type { ConversationEntry } from '@/stores/workbench';
import { groupProcessEntries, type TagGroupInfo } from '@/lib/processGroups';
import { inlineToolPayload } from '@/lib/format';

export type DisplayMessage = ConversationEntry & { tagGroup?: TagGroupInfo };

export type TranscriptRowKind =
  | 'delegation'
  | 'alarm'
  | 'images'
  | 'thinking'
  | 'content'
  | 'error'
  | 'tool'
  | 'toolResult'
  | 'tagGroup'
  | 'meta';

export interface TranscriptRow {
  key: string;
  role: ConversationEntry['role'];
  kind: TranscriptRowKind;
  message: DisplayMessage;
  tool?: ToolCall;
  notice?: TranscriptNotice;
}

export interface CollapsedGroupPreview {
  kind: TranscriptRowKind;
  text: string;
}

export interface CollapsedGroupInfo {
  key: string;
  rows: TranscriptRow[];
  /** Count calls, not their attached results. */
  toolCount: number;
  /** Only the last unsealed group has a preview. */
  preview: CollapsedGroupPreview | null;
}

export interface CollapsedGroupRow {
  key: string;
  kind: 'collapsed';
  group: CollapsedGroupInfo;
}

export type TranscriptNode = TranscriptRow | CollapsedGroupRow;

export function messageHasContent(message: Pick<ConversationEntry, 'content'>): boolean {
  return typeof message.content === 'string' && message.content.trim().length > 0;
}

export function messageStopReason(message: ConversationEntry): string | null {
  const payload = message.payload;
  if (typeof payload !== 'object' || payload === null) return null;
  const record = payload as Record<string, unknown>;
  if (typeof record.stop_reason === 'string') return record.stop_reason;
  const nested = record.message;
  if (
    typeof nested === 'object' &&
    nested !== null &&
    typeof (nested as Record<string, unknown>).stop_reason === 'string'
  )
    return (nested as Record<string, unknown>).stop_reason as string;
  return null;
}

export function messageIsStreaming(message: ConversationEntry): boolean {
  return (
    message.kind === 'stream' &&
    (message as ConversationEntry & { completed?: boolean }).completed !== true
  );
}

/** User messages and completed assistant replies with text carry time/copy. */
export function messageShowsMeta(message: ConversationEntry): boolean {
  if (message.role === 'user') return true;
  return (
    message.role === 'assistant' &&
    messageStopReason(message) === 'completed' &&
    messageHasContent(message)
  );
}

// Chunks contain cumulative text. Scan from the requested end instead of
// splitting the whole reasoning trace into an array on every token.
export function thinkingPreview(text: string, streaming: boolean): string {
  const value = text.trim();
  const endMark = /[。！？…!?.]/u;
  const closer = /[”’」』】）)"']/u;
  function boundary(i: number) {
    const char = value[i]!;
    if (char === '\n' || char === '\r') return true;
    if (!endMark.test(char)) return false;
    const next = value[i + 1];
    if (next && endMark.test(next)) return false;
    return !next || /[。！？…]/u.test(char) || /\s/u.test(next) || closer.test(next);
  }
  const step = streaming ? -1 : 1;
  for (let i = streaming ? value.length - 2 : 0; i >= 0 && i < value.length; i += step) {
    if (!boundary(i)) continue;
    let end = i + 1;
    while (end < value.length && closer.test(value[end]!)) end++;
    if (streaming && end === value.length) continue;
    return (streaming ? value.slice(end) : value.slice(0, end)).trim().replace(/\s+/g, ' ');
  }
  return value.replace(/\s+/g, ' ');
}

const previewSeparator = '\u00a0\u00a0·\u00a0\u00a0';

export function thinkingSummary(message: ConversationEntry): string {
  const preview = thinkingPreview(message.thinking, messageIsStreaming(message));
  return preview ? `${t('Thinking')}${previewSeparator}${preview}` : t('Thinking');
}

export function toolCallLabel(tool: Pick<ToolCall, 'tool_name' | 'arguments'>): string {
  return `${tool.tool_name}${previewSeparator}${inlineToolPayload(tool.arguments ?? {})}`;
}

export function tagGroupLabel(group: TagGroupInfo | undefined): string {
  if (!group) return '';
  if (group.status === 'failed') return t('Failed');
  if (group.kind === 'compact') return group.status === 'compacted' ? t('Compact') : t('Compacting');
  if (group.status === 'retrying')
    return group.total === null ? t('Retrying') : t('Retrying {attempt}/{total}', { attempt: group.attempt ?? 1, total: group.total });
  return t('Processing');
}

export function tagGroupEntryText(entry: ConversationEntry): string {
  if (entry.content.trim()) return entry.content;
  if (entry.thinking.trim()) return entry.thinking;
  if (entry.toolCalls.length) return entry.toolCalls.map((call) => call.tool_name).join(', ');
  return entry.messageType ?? entry.role;
}

export function buildConversationMessages(entries: readonly ConversationEntry[]): DisplayMessage[] {
  return groupProcessEntries([...entries]);
}

interface TranscriptNotice {
  source: string;
  title: string;
}

// Only classify structured Driver metadata. The message text is untrusted
// content, not a sender identity or a reason to hide a user message.
function delegationOf(message: ConversationEntry): TranscriptNotice | undefined {
  const tag = message.tag?.delegation;
  if (!isRecord(tag) || typeof tag.source !== 'string' || !tag.source.trim()) return;
  const source = tag.source;
  switch (tag.kind) {
    case 'request':
      return { source, title: t('Task received') };
    case 'completed':
      return { source, title: t('Task completed') };
    case 'failed':
      return { source, title: t('Task failed') };
  }
}

function alarmDelay(message: ConversationEntry): string | undefined {
  const alarm = message.tag?.alarm;
  if (!isRecord(alarm) || typeof alarm.task_id !== 'string' || !alarm.task_id.trim()) return;
  const seconds = alarm.seconds;
  if (typeof seconds !== 'number' || !Number.isInteger(seconds) || seconds < 1 || seconds > 604800)
    return;
  const parts = [];
  let remaining = seconds;
  for (const [unit, size] of [['d', 86400], ['h', 3600], ['m', 60], ['s', 1]] as const) {
    const count = Math.floor(remaining / size);
    if (count) parts.push(t(`{count}${unit}`, { count }));
    remaining %= size;
  }
  return parts.join(' ');
}

const alarmPrefix = '[Self-scheduled alarm; not a new user instruction.]\n';

/** Flatten grouped messages into atomic transcript rows. */
export function buildTranscriptRows(messages: readonly DisplayMessage[]): TranscriptRow[] {
  const rows: TranscriptRow[] = [];
  for (const message of messages) {
    const push = (kind: TranscriptRowKind, tool?: ToolCall) =>
      rows.push({
        key: `${message.key}:${kind}${tool ? `:${tool.id}` : ''}`,
        role: message.role,
        kind,
        message,
        tool,
      });
    if (message.role === 'user') {
      const delegation = delegationOf(message);
      const delay = alarmDelay(message);
      const notice = delegation ?? (delay ? { title: t('Alarm fired'), source: delay } : undefined);
      if (notice) {
        const kind = delegation ? 'delegation' : 'alarm';
        // Strip the model-only header on a display copy, never in stored history.
        const reminder = kind === 'alarm' && message.content.startsWith(alarmPrefix);
        rows.push({
          key: `${message.key}:${kind}`,
          role: 'user',
          kind,
          message: reminder ? { ...message, content: message.content.slice(alarmPrefix.length) } : message,
          notice,
        });
        continue;
      }
      if (message.images?.length) push('images');
      if (messageHasContent(message)) push('content');
      if (messageShowsMeta(message)) push('meta');
      continue;
    }
    if (message.role === 'tag') {
      if (message.tagGroup) push('tagGroup');
      continue;
    }
    if (message.role === 'assistant') {
      if (message.thinking) push('thinking');
      if (messageHasContent(message)) push('content');
      // Meta sits with the message content, before any folded tool run.
      if (messageShowsMeta(message)) push('meta');
      for (const tool of message.toolCalls) push('tool', tool);
      continue;
    }
    if (message.role === 'tool') {
      push('toolResult');
      continue;
    }
    if (message.content) push('content');
  }
  return rows;
}

// Boundaries are visible conversation rows, never the success of a tool.
export function isGroupableTranscriptRow(row: TranscriptRow): boolean {
  if (row.role === 'user' || row.kind === 'error') return false;
  if (row.kind === 'tagGroup') return row.message.tagGroup?.status !== 'failed';
  return (
    row.kind === 'thinking' ||
    row.kind === 'tool' ||
    row.kind === 'toolResult'
  );
}

export function countToolCalls(rows: readonly TranscriptRow[]): number {
  // A truncated window may begin with a result. It still represents a call.
  // A later batch can reuse the same id, so never deduplicate across batches.
  let count = 0;
  const pending = new Set<string>();
  for (const row of rows) {
    if (row.kind === 'tool') {
      count++;
      if (row.tool) pending.add(row.tool.id);
    } else if (row.kind === 'toolResult') {
      if (!row.message.toolCallId || !pending.delete(row.message.toolCallId)) count++;
    } else pending.clear();
  }
  return count;
}

export function collapsedGroupPreview(
  row: TranscriptRow | undefined,
): CollapsedGroupPreview | null {
  if (!row) return null;
  if (row.kind === 'thinking') return { kind: 'thinking', text: thinkingSummary(row.message) };
  if (row.kind === 'tool')
    return { kind: 'tool', text: row.tool ? toolCallLabel(row.tool) : t('Tool call') };
  if (row.kind === 'toolResult')
    return { kind: 'toolResult', text: row.message.toolName || t('Tool result') };
  if (row.kind === 'tagGroup')
    return { kind: 'tagGroup', text: tagGroupLabel(row.message.tagGroup) };
  return null;
}

export function collapsedGroupSummary(
  group: Pick<CollapsedGroupInfo, 'toolCount' | 'preview'>,
  expanded = false,
): string {
  const count = group.toolCount === 1 ? t('1 tool call') : t('{count} tool calls', { count: group.toolCount });
  if (expanded || !group.preview) return count;
  return `${count}${previewSeparator}${group.preview.text}`;
}

/**
 * Group consecutive groupable rows. Only the final group (if no non-groupable
 * row follows it) receives a preview; earlier groups show only their tool count.
 */
export function groupTranscriptRows(rows: readonly TranscriptRow[]): TranscriptNode[] {
  const nodes: TranscriptNode[] = [];
  let current: TranscriptRow[] = [];
  const flush = () => {
    if (!current.length) return;
    const toolCount = countToolCalls(current);
    // Thinking and Compact already have disclosures. Do not nest a single
    // thought in a second, empty “0 tool calls” disclosure.
    if (!toolCount) {
      for (const row of current) nodes.push(row);
      current = [];
      return;
    }
    const key = `collapsed:${current[0]!.key}`;
    nodes.push({
      key,
      kind: 'collapsed',
      group: {
        key,
        rows: current,
        toolCount,
        preview: null,
      },
    });
    current = [];
  };
  for (const row of rows) {
    if (isGroupableTranscriptRow(row)) current.push(row);
    else {
      flush();
      nodes.push(row);
    }
  }
  flush();
  const last = nodes[nodes.length - 1];
  if (last && last.kind === 'collapsed') {
    last.group.preview = collapsedGroupPreview(last.group.rows[last.group.rows.length - 1]);
  }
  return nodes;
}

export function buildTranscriptNodes(messages: readonly DisplayMessage[]): TranscriptNode[] {
  return groupTranscriptRows(buildTranscriptRows(messages));
}

export function buildConversationDisplay(entries: readonly ConversationEntry[]): {
  messages: DisplayMessage[];
  nodes: TranscriptNode[];
} {
  const messages = buildConversationMessages(entries);
  return { messages, nodes: buildTranscriptNodes(messages) };
}
