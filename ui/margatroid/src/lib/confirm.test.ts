/// <reference types="node" />
import { strict as assert } from 'node:assert';
import { test } from 'node:test';
import { effectScope } from 'vue';
import { confirmCurrent, useConfirm, type ConfirmRequest } from './confirm';

const discard: ConfirmRequest = {
  title: 'Discard this context draft?',
  confirmLabel: 'Discard',
  danger: true,
};

test('one confirmation is pending at a time and answers only its own question', async () => {
  const confirm = useConfirm();
  const pendingTitle = () => confirm.request.value?.title;
  assert.equal(confirm.request.value, null);
  // Answering when nothing is pending changes nothing.
  confirm.accept();
  confirm.dismiss();
  assert.equal(confirm.request.value, null);

  const first = confirm.ask(discard);
  assert.equal(pendingTitle(), discard.title);
  // A second question is refused instead of replacing the one on screen, so a
  // late click cannot confirm an action the user never saw.
  assert.equal(await confirm.ask({ title: 'Delete?', confirmLabel: 'Delete' }), false);
  assert.equal(pendingTitle(), discard.title);

  confirm.accept();
  assert.equal(await first, true);
  assert.equal(confirm.request.value, null);

  // The same answer cannot be delivered twice, and dismissing answers false.
  confirm.accept();
  const second = confirm.ask({ title: 'Delete?', confirmLabel: 'Delete', danger: true });
  confirm.dismiss();
  confirm.dismiss();
  assert.equal(await second, false);
  assert.equal(confirm.request.value, null);
});

test('unmounting the owner dismisses the question it asked', async () => {
  const scope = effectScope();
  const confirm = scope.run(() => useConfirm())!;
  const answer = confirm.ask(discard);
  assert.notEqual(confirm.request.value, null);
  scope.stop();
  assert.equal(confirm.request.value, null);
  assert.equal(await answer, false);
});

test('confirmCurrent drops the action when the state it described changed', async () => {
  const asked: ConfirmRequest[] = [];
  const answers: ((accepted: boolean) => void)[] = [];
  const ask = (request: ConfirmRequest) => {
    asked.push(request);
    return new Promise<boolean>((resolve) => answers.push(resolve));
  };
  const answer = (accepted: boolean) => answers.shift()!(accepted);
  let revision = 'a'.repeat(64);
  let index = 1;

  // Unchanged state: the action continues after the answer.
  const kept = confirmCurrent(ask, discard, () => [revision, index]);
  answer(true);
  assert.equal(await kept, true);

  // The revision moved while the dialog was open: the action is dropped.
  const stale = confirmCurrent(ask, discard, () => [revision, index]);
  revision = 'b'.repeat(64);
  answer(true);
  assert.equal(await stale, false);

  // The selection moved while the dialog was open: the action is dropped.
  const reselected = confirmCurrent(ask, discard, () => [revision, index]);
  index = 2;
  answer(true);
  assert.equal(await reselected, false);

  // A declined answer, and a state that cannot be read, never proceed.
  const declined = confirmCurrent(ask, discard, () => [revision, index]);
  answer(false);
  assert.equal(await declined, false);
  const count = asked.length;
  assert.equal(
    await confirmCurrent(ask, discard, () => {
      throw new Error('no longer readable');
    }),
    false,
  );
  assert.equal(asked.length, count);
  assert.equal(answers.length, 0);
});

test('confirmCurrent shows its question through the controller and reports the answer', async () => {
  const confirm = useConfirm();
  const token = 1;
  const pending = confirmCurrent(confirm.ask, discard, () => [token]);
  assert.deepEqual(confirm.request.value, discard);
  confirm.accept();
  assert.equal(await pending, true);
  assert.equal(confirm.request.value, null);
});
