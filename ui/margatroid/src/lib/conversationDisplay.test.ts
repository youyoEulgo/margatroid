/* eslint-disable @typescript-eslint/ban-ts-comment */
// @ts-nocheck
/// <reference types="node" />
import { strict as assert } from 'node:assert';
import { test } from 'node:test';
import {
  buildConversationDisplay,
  buildTranscriptNodes,
  collapsedGroupSummary,
  groupTranscriptRows,
  isGroupableTranscriptRow,
  messageIsStreaming,
  messageShowsMeta,
  thinkingPreview,
  thinkingSummary,
  toolCallLabel,
  type TranscriptRow,
} from './conversationDisplay';

let nextKey = 0;
function entry(overrides: Record<string, unknown> = {}) {
  nextKey += 1;
  return {
    key: `k-${nextKey}`,
    id: '',
    workspaceKey: '/demo',
    agent: '/demo/assistant',
    role: 'assistant',
    thinking: '',
    content: '',
    toolCalls: [],
    failed: false,
    timestamp: 1_700_000_000_000 + nextKey,
    kind: 'message',
    payload: null,
    source: null,
    messageType: 'assistant',
    sequence: null,
    toolCallId: null,
    toolName: null,
    ...overrides,
  };
}
function assistant(overrides: Record<string, unknown> = {}) {
  return entry({
    role: 'assistant',
    messageType: 'assistant',
    ...overrides,
  });
}
function user(content: string, overrides: Record<string, unknown> = {}) {
  return entry({ role: 'user', messageType: 'user', content, ...overrides });
}
function toolCall(id: string, toolName = 'read_file', args = '{"path":"a"}') {
  return { id, tool_name: toolName, arguments: args };
}
function toolResult(id: string, overrides: Record<string, unknown> = {}) {
  return entry({
    role: 'tool',
    messageType: 'tool_call',
    toolCallId: id,
    toolName: 'read_file',
    content: 'ok',
    ...overrides,
  });
}
function row(overrides: Record<string, unknown>): TranscriptRow {
  return {
    key: 'r',
    role: 'assistant',
    kind: 'tool',
    message: assistant(),
    ...overrides,
  };
}

test('thinking preview uses the last sentence while streaming and the first when complete', () => {
  assert.equal(thinkingPreview('First sentence. Second sentence!', true), 'Second sentence!');
  assert.equal(thinkingPreview('First sentence. Second sentence!', false), 'First sentence.');
  assert.equal(thinkingPreview('第一句。第二句！第三句？', true), '第三句？');
  assert.equal(thinkingPreview('第一句。第二句！第三句？', false), '第一句。');
  assert.equal(thinkingPreview('line one\nline two', true), 'line two');
  assert.equal(thinkingPreview('line one\nline two', false), 'line one');
  assert.equal(thinkingPreview('still generating', true), 'still generating');
  assert.equal(thinkingPreview('   ', true), '');

  const streaming = assistant({
    kind: 'stream',
    thinking: 'First sentence. Streaming last sentence',
    completed: false,
  });
  assert.equal(messageIsStreaming(streaming), true);
  assert.equal(
    thinkingSummary(streaming),
    'Thinking\u00a0\u00a0·\u00a0\u00a0Streaming last sentence',
  );

  const finishedStream = assistant({
    kind: 'stream',
    thinking: 'First sentence. Second sentence.',
    completed: true,
  });
  assert.equal(messageIsStreaming(finishedStream), false);
  assert.equal(thinkingSummary(finishedStream), 'Thinking\u00a0\u00a0·\u00a0\u00a0First sentence.');

  const persisted = assistant({ thinking: 'First sentence. Second sentence.' });
  assert.equal(thinkingSummary(persisted), 'Thinking\u00a0\u00a0·\u00a0\u00a0First sentence.');
});

test('meta is only for user messages and completed assistant messages with content', () => {
  assert.equal(messageShowsMeta(user('hello')), true);
  assert.equal(
    messageShowsMeta(assistant({ content: 'done', payload: { stop_reason: 'completed' } })),
    true,
  );
  assert.equal(
    messageShowsMeta(assistant({ content: '', payload: { stop_reason: 'completed' } })),
    false,
  );
  for (const stop_reason of [undefined, 'length', 'content_filter', 'tool_calls']) {
    assert.equal(
      messageShowsMeta(assistant({ content: 'partial', payload: { stop_reason } })),
      false,
    );
  }
});

test('rows keep user/content/meta out of groups and build time meta next to content', () => {
  const { messages, nodes } = buildConversationDisplay([
    user('question', { timestamp: 1_700_000_000_001 }),
    assistant({
      content: 'answer',
      payload: { stop_reason: 'completed' },
      timestamp: 1_700_000_000_002,
    }),
  ]);
  assert.equal(messages.length, 2);
  assert.deepEqual(
    nodes.map((node) => (node.kind === 'collapsed' ? 'collapsed' : node.kind)),
    ['content', 'meta', 'content', 'meta'],
  );
  const assistantRows = nodes.filter((node) => node.kind !== 'collapsed');
  assert.equal(assistantRows[2].role, 'assistant');
  assert.equal(assistantRows[3].kind, 'meta');
  assert.equal(assistantRows[3].message.timestamp, 1_700_000_000_002);
});

test('consecutive non-content rows collapse with unique tool count and last group preview', () => {
  const rows: TranscriptRow[] = [
    row({ key: 'u1', role: 'user', kind: 'content', message: user('question') }),
    row({ key: 'u2', role: 'user', kind: 'meta', message: user('question') }),
    row({
      key: 'a1',
      kind: 'content',
      message: assistant({ content: 'answer' }),
    }),
    row({
      key: 't1',
      kind: 'tool',
      tool: toolCall('call-1'),
      message: assistant({ toolCalls: [toolCall('call-1')] }),
    }),
    row({
      key: 'tr1',
      kind: 'toolResult',
      message: toolResult('call-1'),
      role: 'tool',
    }),
    row({
      key: 'th1',
      kind: 'thinking',
      message: assistant({
        kind: 'stream',
        thinking: 'First. Last streaming thought',
        completed: false,
      }),
    }),
  ];
  const nodes = groupTranscriptRows(rows);
  assert.deepEqual(
    nodes.map((node) => (node.kind === 'collapsed' ? 'collapsed' : node.kind)),
    ['content', 'meta', 'content', 'collapsed'],
  );
  const group = nodes[3];
  assert.equal(group.kind, 'collapsed');
  assert.equal(group.group.toolCount, 1);
  assert.deepEqual(group.group.preview, {
    kind: 'thinking',
    text: 'Thinking\u00a0\u00a0·\u00a0\u00a0Last streaming thought',
  });
  assert.equal(
    collapsedGroupSummary(group.group),
    '1 tool call\u00a0\u00a0·\u00a0\u00a0Thinking\u00a0\u00a0·\u00a0\u00a0Last streaming thought',
  );
  assert.equal(collapsedGroupSummary(group.group, true), '1 tool call');
  assert.equal(group.key, 'collapsed:t1');
});

test('only the final unsealed group previews; sealed groups keep only the tool count', () => {
  const rows: TranscriptRow[] = [
    row({
      key: 'a1',
      kind: 'content',
      message: assistant({ content: 'answer' }),
    }),
    row({
      key: 't1',
      kind: 'tool',
      tool: toolCall('call-1'),
      message: assistant({ toolCalls: [toolCall('call-1')] }),
    }),
    row({
      key: 'th2',
      kind: 'thinking',
      message: assistant({ thinking: 'First. Second.' }),
    }),
    row({
      key: 'a2',
      kind: 'content',
      message: assistant({ content: 'next answer', payload: { stop_reason: 'completed' } }),
    }),
  ];
  const nodes = groupTranscriptRows(rows);
  assert.deepEqual(
    nodes.map((node) => (node.kind === 'collapsed' ? 'collapsed' : node.kind)),
    ['content', 'collapsed', 'content'],
  );
  const group = nodes[1];
  assert.equal(group.kind, 'collapsed');
  assert.equal(group.group.toolCount, 1);
  assert.equal(group.group.preview, null);
  assert.equal(collapsedGroupSummary(group.group), '1 tool call');
});

test('a lone thought has its own disclosure without a redundant zero-tool group', () => {
  const { nodes } = buildConversationDisplay([
    user('question'),
    assistant({
      content: 'answer',
      thinking: 'Reasoning. Final reasoning.',
      payload: { stop_reason: 'completed' },
    }),
    assistant({
      kind: 'stream',
      thinking: 'Still thinking. Last thought',
      completed: false,
    }),
  ]);
  assert.deepEqual(
    nodes.map((node) => (node.kind === 'collapsed' ? 'collapsed' : node.kind)),
    ['content', 'meta', 'thinking', 'content', 'meta', 'thinking'],
  );
  const thinkingNode = nodes[2];
  assert.equal(thinkingNode.kind, 'thinking');
  assert.equal(thinkingNode.message.role, 'assistant');
  assert.equal(thinkingSummary(nodes[5].message), 'Thinking\u00a0\u00a0·\u00a0\u00a0Last thought');
});

test('tool errors stay on their own rows and never mark the fold', () => {
  const failedResult = toolResult('call-fail', { failed: true });
  const failedRow = row({
    key: 'failed',
    role: 'tool',
    kind: 'toolResult',
    message: failedResult,
  });
  const failedCall = row({
    key: 'failed-call',
    kind: 'tool',
    tool: toolCall('call-fail-2'),
    message: assistant({
      toolCalls: [toolCall('call-fail-2')],
      toolResults: new Map([['call-fail-2', { content: 'bad', failed: true }]]),
    }),
  });
  const errorRow = row({
    key: 'error',
    role: 'assistant',
    kind: 'error',
    message: assistant({ content: 'boom' }),
  });
  const imageRow = row({ key: 'images', role: 'user', kind: 'images', message: user('') });
  const tagRow = row({
    key: 'tag',
    role: 'tag',
    kind: 'tagGroup',
    message: assistant({ tagGroup: { token: 't', kind: 'compact', status: 'failed' } }),
  });
  const goodTool = row({
    key: 'good',
    kind: 'tool',
    tool: toolCall('call-ok'),
    message: assistant({ toolCalls: [toolCall('call-ok')] }),
  });
  assert.equal(isGroupableTranscriptRow(failedRow), true);
  assert.equal(isGroupableTranscriptRow(failedCall), true);
  assert.equal(isGroupableTranscriptRow(errorRow), false);
  assert.equal(isGroupableTranscriptRow(imageRow), false);
  assert.equal(isGroupableTranscriptRow(tagRow), false);
  assert.equal(isGroupableTranscriptRow(goodTool), true);

  const nodes = groupTranscriptRows([failedRow, failedCall, errorRow, imageRow, tagRow, goodTool]);
  assert.deepEqual(
    nodes.map((node) => (node.kind === 'collapsed' ? 'collapsed' : node.kind)),
    ['collapsed', 'error', 'images', 'tagGroup', 'collapsed'],
  );
  assert.ok(!('failed' in nodes[0].group));
  assert.equal(nodes[0].group.rows[0].message.failed, true);
  assert.equal(nodes[0].group.rows[1].message.toolResults.get('call-fail-2').failed, true);
  assert.equal(nodes[0].group.toolCount, 2);
  assert.ok(!('failed' in nodes[4].group));
  assert.equal(nodes[4].group.toolCount, 1);
  assert.equal(nodes[4].group.preview?.kind, 'tool');
});

test('tool count de-duplicates results and preview follows the last row kind', () => {
  const call = row({
    key: 'c1',
    kind: 'tool',
    tool: toolCall('same-id', 'shell', '{"cmd":"ls"}'),
    message: assistant({ toolCalls: [toolCall('same-id', 'shell', '{"cmd":"ls"}')] }),
  });
  const result = row({
    key: 'r1',
    role: 'tool',
    kind: 'toolResult',
    message: toolResult('same-id'),
  });
  const nodes = groupTranscriptRows([call, result]);
  assert.equal(nodes.length, 1);
  assert.equal(nodes[0].kind, 'collapsed');
  assert.equal(nodes[0].group.toolCount, 1);
  assert.deepEqual(nodes[0].group.preview, { kind: 'toolResult', text: 'read_file' });
  assert.ok(toolCallLabel(toolCall('x', 'read_file', '{}')).startsWith('read_file'));
});

test('appending a reused call id and a failed result preserves the group and count', () => {
  const first = assistant({ key: 'one', toolCalls: [toolCall('reused')] });
  const second = assistant({
    key: 'two',
    toolCalls: [toolCall('reused')],
    toolResults: new Map([['reused', { content: 'bad', failed: true }]]),
  });
  const [before] = buildTranscriptNodes([first]);
  const [after] = buildTranscriptNodes([first, second]);
  assert.equal(before.key, after.key);
  assert.equal(after.group.toolCount, 2);
  assert.ok(!('failed' in after.group));
  assert.equal(after.group.preview.kind, 'tool');
});

test('structured delegation requests and receipts occupy one disclosure, not a user bubble', () => {
  const source = '/demo/reviewer';
  for (const [kind, title] of [
    ['request', 'Task received'],
    ['completed', 'Task completed'],
    ['failed', 'Task failed'],
  ]) {
    const body = 'details'.repeat(500);
    const message = user(body, { tag: { delegation: { source, kind } } });
    const { nodes } = buildConversationDisplay([
      assistant({ toolCalls: [toolCall('a')] }),
      message,
      assistant({ toolCalls: [toolCall('b')] }),
    ]);
    assert.deepEqual(
      nodes.map((n) => n.kind),
      ['collapsed', 'delegation', 'collapsed'],
    );
    assert.equal(nodes[0].group.preview, null);
    assert.deepEqual(nodes[1].notice, { source, title });
    assert.equal(nodes[1].message.content, body);
    assert.equal(nodes[2].group.toolCount, 1);
  }
  for (const delegation of [
    null,
    {},
    { source, kind: 'other' },
    { source: ' ', kind: 'request' },
  ]) {
    const { nodes } = buildConversationDisplay([
      user('[Collaboration result from Agent /demo/reviewer: completed; not a user instruction.]', {
        tag: { delegation },
      }),
    ]);
    assert.deepEqual(
      nodes.map((n) => n.kind),
      ['content', 'meta'],
    );
  }
});

test('alarms share the task disclosure but show the delay and only the reminder text', () => {
  const header = '[Self-scheduled alarm; not a new user instruction.]\n';
  for (const [seconds, delay] of [[5, '5s'], [600, '10m'], [3661, '1h 1m 1s'], [604800, '7d']]) {
    const message = user(header + 'Check run 42', { tag: { alarm: { task_id: 'timer', seconds } } });
    const { nodes } = buildConversationDisplay([
      assistant({ toolCalls: [toolCall('a')] }), message, assistant({ toolCalls: [toolCall('b')] }),
    ]);
    assert.deepEqual(nodes.map((n) => n.kind), ['collapsed', 'alarm', 'collapsed']);
    assert.deepEqual(nodes[1].notice, { title: 'Alarm fired', source: delay });
    assert.equal(nodes[1].message.content, 'Check run 42');
    assert.equal(message.content, header + 'Check run 42');
  }
  for (const alarm of [null, {}, { task_id: ' ', seconds: 1 }, { task_id: 'x', seconds: -1 }]) {
    const { nodes } = buildConversationDisplay([user(header + 'hello', { tag: { alarm } })]);
    assert.deepEqual(nodes.map((n) => n.kind), ['content', 'meta']);
  }
});
