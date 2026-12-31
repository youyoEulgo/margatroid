/// <reference types="node" />
import { strict as assert } from 'node:assert';
import { test } from 'node:test';
import { computed } from 'vue';
import { locale, setLocale, t } from './index';
import shell from './zh-CN/shell';
import components from './zh-CN/components';
import driver from './zh-CN/driver';
import advanced from './zh-CN/advanced';
import core from './zh-CN/core';
import transcript from './zh-CN/transcript';
import { collapsedGroupSummary } from '@/lib/conversationDisplay';
import { syncPayloadLabel } from '@/lib/syncPayload';

test('locale changes update existing views without translating interpolated data', () => {
  const message = computed(() => t('Message {name}...', { name: 'Settings {name} $&' }));
  const status = computed(() => syncPayloadLabel({ phase: 'retry', attempt: 1, total: 3 }));
  assert.equal(locale.value, 'en');
  assert.equal(message.value, 'Message Settings {name} $&...');
  assert.equal(status.value, 'Retrying 1/3');
  try {
    setLocale('zh-CN');
    assert.equal(message.value, '给 Settings {name} $& 发消息…');
    assert.equal(status.value, '正在重试 1/3');
    assert.equal(t('Alarm fired'), '闹钟已响');
    assert.equal(collapsedGroupSummary({ toolCount: 2, preview: null }), '2 次工具调用');
    assert.equal(t('Untranslated {input}', { input: 'Settings' }), 'Untranslated Settings');
    assert.equal(t('constructor'), 'constructor');
    setLocale('unknown');
    assert.equal(locale.value, 'zh-CN');
  } finally {
    setLocale('en');
  }
  assert.equal(status.value, 'Retrying 1/3');
});

test('shared Chinese UI keys are unique and preserve named parameters', () => {
  const keys = new Set<string>();
  const params = (text: string) => (text.match(/\{\w+\}/g) ?? []).sort();
  for (const catalog of [shell, components, driver, advanced, core, transcript]) {
    for (const [key, value] of Object.entries(catalog)) {
      assert.ok(!keys.has(key), key);
      keys.add(key);
      assert.ok(value.trim(), key);
      assert.deepEqual(params(value), params(key), key);
    }
  }
});
