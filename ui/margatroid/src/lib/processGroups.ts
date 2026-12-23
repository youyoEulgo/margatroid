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
  entries: ConversationEntry[];
}

export type TagGroupMessage = ConversationEntry & { tagGroup?: TagGroupInfo };

function tagToken(message: ConversationEntry): string | null {
  const token = message.tag?.token;
  if (typeof token === 'string' && token.trim()) return token;
  // A compact summary is self-contained; separate summaries need no shared token.
  return message.role === 'assistant' && hasTagField(message.tag, 'compact')
    ? `compact:${message.key}`
    : null;
}

function hasTagField(tag: AgentTag | null | undefined, field: string): boolean {
  return isRecord(tag) && field in tag;
}

/**
 * Collapse tagged standard messages into Driver process groups keyed by
 * `tag.token`. Driver errors and retry phases now arrive through
 * `driver_state`/`agent.driver.notify`; tags are optional metadata and never
 * required. Every entry stays ordered by the evaluated Block order.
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
    const compact = group.entries.some((entry) => hasTagField(entry.tag, 'compact'));
    const failed = group.entries.some((entry) => hasTagField(entry.tag, 'failed'));
    const hasAssistant = group.entries.some((entry) => entry.role === 'assistant');
    let retryAttempt: number | null = null;
    let retryTotal: number | null = null;
    for (const entry of group.entries) {
      const retry = isRecord(entry.tag) && isRecord(entry.tag.retry) ? entry.tag.retry : null;
      if (!retry) continue;
      retryAttempt = typeof retry.attempt === 'number' ? retry.attempt : retryAttempt;
      retryTotal = typeof retry.total === 'number' ? retry.total : retryTotal;
    }
    const first = group.entries[0]!;
    const status: TagGroupStatus = failed
      ? 'failed'
      : compact
        ? hasAssistant
          ? 'compacted'
          : 'compacting'
        : hasAssistant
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
      toolCallId: null,
      toolName: null,
      tag: first.tag ?? null,
      tagGroup: {
        token,
        kind: compact ? 'compact' : 'inference',
        status,
        attempt: retryAttempt,
        total: retryTotal,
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
    if (
      group.entries.some((entry) => hasTagField(entry.tag, 'compact')) &&
      !group.entries.some((entry) => hasTagField(entry.tag, 'failed'))
    )
      continue;
    if (message.role === 'tag') continue;
    output.push(message);
  }
  return output;
}
