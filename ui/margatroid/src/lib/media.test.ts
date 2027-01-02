/// <reference types="node" />
import { strict as assert } from 'node:assert';
import { test } from 'node:test';
import { h } from 'vue';
import { renderToString } from 'vue/server-renderer';
import MediaPreview from '@/components/MediaPreview.vue';
import { isAgentMessage } from '@/types/protocol';
import { MEDIA_ACCEPT, importAttachments, importMedia, wireMedia } from './images';
import { originalImages, setOriginalImages } from './imagePreference';
import { MAX_BASE64_BYTES, decodedSize, transferFiles } from './media';

const rawLimit = (MAX_BASE64_BYTES * 3) / 4;
const MiB = 1024 * 1024;

test('raw media keep their exact bytes, with canonical MIME even for empty browser types', async () => {
  const cases = [
    ['mp3', 'ID3', 'audio/mpeg'],
    ['wav', 'RIFF1234WAVE', 'audio/wav'],
    ['flac', 'fLaC', 'audio/flac'],
    ['ogg', 'OggS', 'audio/ogg'],
    ['m4a', '1234ftypisom', 'audio/mp4'],
    ['mp4', '1234ftypisom', 'video/mp4'],
    ['mov', '1234ftypqt  ', 'video/quicktime'],
    ['webm', '\x1aE\xdf\xa3webm', 'video/webm'],
    ['pdf', '%PDF-1.7', 'application/pdf'],
  ] as const;
  for (const [ext, magic, media_type] of cases) {
    const binary = magic + '\0\xff';
    const file = new File([Uint8Array.from(binary, (c) => c.charCodeAt(0))], `example.${ext}`);
    const draft = await importMedia(file);
    assert.ok(MEDIA_ACCEPT.split(',').includes(media_type));
    assert.equal(draft.size, file.size);
    const data = wireMedia([draft]);
    assert.deepEqual(data, [{ media_type, data: btoa(binary) }]);
    assert.ok(isAgentMessage({ type: 'user', content: '', data }));
    assert.ok(
      isAgentMessage({
        type: 'tool_call',
        content: '',
        tool_call_id: '1',
        tool_name: 'read',
        failed: false,
        data,
      }),
    );
  }
  await assert.rejects(importMedia(new File(['<html>'], 'fake.pdf', { type: 'application/pdf' })));
  await assert.rejects(importMedia(new File([], 'empty.mp3')), /Empty/);
});

test('QuickTime and MP4 use signatures plus extension or MIME, not a fixed brand list', async () => {
  for (const atom of ['ftyp', 'moov', 'mdat', 'wide', 'free']) {
    const header = `1234${atom}xxxx`;
    for (const file of [
      new File([header], 'clip.MOV'),
      new File([header], 'clip', { type: 'video/quicktime' }),
    ]) {
      assert.equal((await importMedia(file)).media_type, 'video/quicktime');
    }
  }
  for (const [ext, type] of [
    ['mp4', 'video/mp4'],
    ['m4a', 'audio/mp4'],
  ] as const) {
    const item = await importMedia(new File(['1234ftypzzzz'], `clip.${ext}`));
    assert.equal(item.media_type, type);
    await assert.rejects(importMedia(new File(['1234moov'], `clip.${ext}`)));
  }
  await assert.rejects(
    importMedia(new File(['1234junk'], 'clip.mov', { type: 'video/quicktime' })),
  );
  await assert.rejects(importMedia(new File(['1234ftypavif'], 'clip.avif')));
});

test('drop and paste import mixed files once and leave text-only transfers alone', async () => {
  const files = [
    new File(['ID3'], 'a.mp3'),
    new File(['1234ftyp'], 'b.mp4'),
    new File(['%PDF-'], 'c.pdf'),
  ];
  const text = { kind: 'string' };
  const items = [
    text,
    ...files.map((file) => ({ kind: 'file', getAsFile: () => file })),
    { kind: 'file', getAsFile: () => null },
  ];
  const transfer = (files: File[], items: unknown[]) =>
    transferFiles({ files, items } as unknown as DataTransfer);
  assert.deepEqual(transferFiles(null), []);
  assert.deepEqual(transfer([], [text]), []);
  assert.deepEqual(transfer(files, items), files);
  const imported = await importAttachments(transfer([], items), []);
  assert.deepEqual(
    imported.map((item) => item.media_type),
    ['audio/mpeg', 'video/mp4', 'application/pdf'],
  );
});

test('draft imports are atomic and check existing attachments before reading raw files', async () => {
  const pdf = new File(['%PDF-'], 'a.pdf', { type: 'application/pdf' });
  const item = await importMedia(pdf);
  const draft = [item];
  await assert.rejects(importAttachments([pdf, new File(['bogus'], 'wrong.mov')], draft));
  assert.deepEqual(draft, [item]);
  const full = { ...item, size: rawLimit };
  const remaining = { ...item, size: 5 * MiB - pdf.size };
  const largeDraft = [full, full, remaining];
  assert.equal((await importAttachments([pdf], largeDraft)).length, 1);
  const extra = new File(['ID3'], 'extra.mp3', { type: 'audio/mpeg' });
  extra.slice = () => {
    throw new Error('unexpected read');
  };
  await assert.rejects(importAttachments([pdf, extra], largeDraft), /20 MiB/);
  await assert.rejects(importAttachments([extra], Array(8).fill(item)), /8 attachments/);
});

test('the original-image preference applies to the next import without a reload', async () => {
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'window');
  const values = new Map<string, string>();
  const localStorage = { getItem: values.get.bind(values), setItem: values.set.bind(values) };
  try {
    Object.defineProperty(globalThis, 'window', { value: { localStorage }, configurable: true });
    assert.equal(originalImages(), false);
    assert.equal(setOriginalImages(true), true);
    const item = await importMedia(new File(['GIF89a'], 'test.gif'));
    assert.equal(item.data, btoa('GIF89a'));
    assert.equal(setOriginalImages(false), true);
    assert.equal(originalImages(), false);
  } finally {
    if (previous) Object.defineProperty(globalThis, 'window', previous);
    else Reflect.deleteProperty(globalThis, 'window');
  }
});

test('original images bypass canvas; compressed imports use final not source size', async () => {
  const file = new File(['GIF89a'], 'animated.gif', { type: 'image/gif' });
  assert.deepEqual(wireMedia([await importMedia(file, true)]), [
    { media_type: 'image/gif', data: btoa('GIF89a') },
  ]);
  const canvas = {
    getContext: () => ({ drawImage() {}, getImageData: () => ({ data: [0, 0, 0, 255] }) }),
    toBlob: (callback: BlobCallback, type: string) => callback(new Blob(['compressed'], { type })),
  };
  const globals = {
    document: globalThis.document,
    createImageBitmap: globalThis.createImageBitmap,
  };
  try {
    Object.assign(globalThis, {
      document: { createElement: () => canvas },
      createImageBitmap: async () => ({ width: 2000, height: 1000, close() {} }),
    });
    Object.defineProperty(file, 'size', { value: 30 * MiB });
    const result = await importMedia(file);
    assert.equal(result.media_type, 'image/jpeg');
    assert.equal(atob(result.data), 'compressed');
    assert.equal(result.size, 10);
    await assert.rejects(importMedia(file, true), /10 MiB/);
  } finally {
    Object.assign(globalThis, globals);
  }
});

test('oversized raw input is rejected before file I/O; final budgets account for padding', async () => {
  const file = new File([], 'large.pdf', { type: 'application/pdf' });
  Object.defineProperty(file, 'size', { value: rawLimit + 1 });
  file.slice = file.arrayBuffer = () => {
    throw new Error('unexpected read');
  };
  await assert.rejects(importMedia(file), /10 MiB/);
  assert.equal(decodedSize('QQ=='), 1);
  assert.equal(decodedSize('QUI='), 2);
  const full = { media_type: 'audio/mpeg', data: 'A'.repeat(MAX_BASE64_BYTES), size: 1 };
  const remainder = { ...full, data: 'A'.repeat(Math.ceil((5 * MiB) / 3) * 4 - 1) + '=' };
  assert.equal(wireMedia([full, full, remainder]).length, 3);
  assert.throws(
    () => wireMedia([full, full, { ...remainder, data: remainder.data.slice(0, -1) + 'A' }]),
    /20 MiB/,
  );
  assert.throws(() => wireMedia([{ ...full, data: full.data + 'AA==' }]), /10 MiB/);
  assert.throws(() => wireMedia([full, full, full]), /20 MiB/);
  assert.throws(() => wireMedia(Array(9).fill(full)), /8 attachments/);
});

test('history renders only allowlisted media with no active PDF embedding or autoplay', async () => {
  const render = (media_type: string, data = 'YWJj') =>
    renderToString(h(MediaPreview, { item: { media_type, data }, number: 1 }));
  assert.match(await render('image/webp'), /<img /);
  for (const type of ['audio/mpeg', 'video/mp4']) {
    const html = await render(type);
    assert.match(html, /<(audio|video) .*controls.*preload="none"/);
    assert.doesNotMatch(html, /<img|autoplay/);
  }
  const pdf = await render('application/pdf');
  assert.match(pdf, /PDF 1 · 3 B/);
  assert.doesNotMatch(pdf, /data:|<iframe|<object|<embed/);
  for (const [media_type, data] of [
    ['text/html', 'YWJj'],
    ['image/png', '!==='],
    ['image/svg+xml', 'YWJj'],
  ] as const) {
    assert.equal(
      isAgentMessage({ type: 'user', content: '', data: [{ media_type, data }] }),
      false,
    );
    assert.doesNotMatch(await render(media_type, data), /data:/);
  }
});
