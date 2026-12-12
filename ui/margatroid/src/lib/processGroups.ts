import { isRecord, type AgentTag } from '@/types/protocol';
import type { ConversationEntry } from '@/stores/workbench';

export type TagGroupStatus = 'compacting' | 'compacted' | 'processing' | 'retrying' | 'failed';
export type TagGroupKind = 'compact' | 'inference';

export interface TagGroupInfo {
  token: string;
  kind: TagGroupKind;
  status: TagGroupStatus;
  attempt: number | null;
  total: number | null;
  error: string | null;
  entries: ConversationEntry[];
}

export type TagGroupMessage = ConversationEntry & { tagGroup?: TagGroupInfo };

function tagToken(message: ConversationEntry): string | null {
  const token = message.tag?.token;
  return typeof token === 'string' && token.trim() ? token : null;
}

function hasTagField(tag: AgentTag | null | undefined, field: string): boolean {
  return isRecord(tag) && field in tag;
}

function isFailedTag(tag: AgentTag | null | undefined): boolean {
  return isRecord(tag) && isRecord(tag.failed);
}

function groupFailed(entries: ConversationEntry[]): boolean {
  return entries.some((entry) => isFailedTag(entry.tag));
}

function groupCompact(entries: ConversationEntry[]): boolean {
  return entries.some((entry) => hasTagField(entry.tag, 'compact'));
}

/**
 * Collapse tagged Agent messages into Driver process groups. A group is keyed
 * by tag.token and keeps every real sequence for its expandable history. The
 * assistant/tool rows of a successful inference group are emitted directly;
 * a failed group keeps its summary visible so the terminal error is never
 * hidden by partial assistant output.
 */
export function groupProcessEntries(messages: ConversationEntry[]): TagGroupMessage[] {
  const groups = new Map<string, { entries: ConversationEntry[]; first: number }>();
  messages.forEach((message, index) => {
    const token = tagToken(message);
    if (!token) return;
    const current = groups.get(token) ?? { entries: [], first: index };
    current.entries.push(message);
    groups.set(token, current);
  });
  if (!groups.size) return messages;

  const summaries = new Map<string, TagGroupMessage>();
  for (const [token, group] of groups) {
    const compact = groupCompact(group.entries);
    const failed = groupFailed(group.entries);
    const hasAssistant = group.entries.some(
      (entry) => entry.role === 'assistant' || entry.role === 'compact',
    );
    const hasFullAssistant = group.entries.some(
      (entry) =>
        (entry.role === 'assistant' || entry.role === 'compact') &&
        (entry.kind !== 'stream' || entry.payload !== null),
    );
    let retryAttempt: number | null = null;
    let retryTotal: number | null = null;
    let error: string | null = null;
    for (const entry of group.entries) {
      if (entry.role === 'error') error = entry.content;
      const retry = isRecord(entry.tag) && isRecord(entry.tag.retry) ? entry.tag.retry : null;
      if (!retry) continue;
      retryAttempt = typeof retry.attempt === 'number' ? retry.attempt : retryAttempt;
      retryTotal = typeof retry.total === 'number' ? retry.total : retryTotal;
    }
    const first = group.entries[0]!;
    const status: TagGroupStatus = failed
      ? 'failed'
      : compact
        ? hasFullAssistant
          ? 'compacted'
          : 'compacting'
        : hasFullAssistant
          ? 'processing'
          : retryAttempt !== null
            ? 'retrying'
            : 'processing';
    summaries.set(token, {
      ...first,
      key: `tag:${token}`,
      id: `tag:${token}`,
      role: 'tag',
      kind: 'tagGroup',
      thinking: '',
      content: '',
      toolCalls: [],
      failed: false,
      timestamp: first.timestamp,
      payload: null,
      source: null,
      messageType: 'tag',
      sequence: first.sequence,
      toolCallId: null,
      toolName: null,
      tag: first.tag ?? null,
      tagGroup: {
        token,
        kind: compact ? 'compact' : 'inference',
        status,
        attempt: retryAttempt,
        total: retryTotal,
        error,
        entries: group.entries,
      },
    });
    if (!failed && !compact && hasAssistant) summaries.delete(token);
  }

  const emitted = new Set<string>();
  const output: TagGroupMessage[] = [];
  for (const message of messages) {
    const token = tagToken(message);
    if (!token) {
      output.push(message);
      continue;
    }
    const group = groups.get(token)!;
    if (!emitted.has(token)) {
      emitted.add(token);
      const summary = summaries.get(token);
      if (summary) output.push(summary);
    }
    if (groupCompact(group.entries)) continue;
    if (message.role === 'tag' || message.role === 'error') continue;
    output.push(message);
  }
  return output;
}
