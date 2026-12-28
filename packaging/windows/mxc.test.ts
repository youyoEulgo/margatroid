import { expect, test } from 'bun:test';
import { checkMxcHost } from '../../install';

function result(stdout: string, exitCode = 0) {
  return () => ({ success: exitCode === 0, exitCode, stdout: Buffer.from(stdout) });
}

test('MXC accepts a supported host for both operations', () => {
  const supported = result('{"tier":"base-container"}');
  checkMxcHost('install', supported);
  checkMxcHost('package', supported);
});

test('only package staging tolerates an unsupported or failed host probe', () => {
  for (const probe of [
    result('{"tier":"unsupported"}'),
    result('{"tier":"base-container"}', 1),
    result('invalid'),
    () => { throw Error('probe unavailable'); },
  ]) {
    expect(() => checkMxcHost('install', probe)).toThrow('MXC ProcessContainer');
    checkMxcHost('package', probe);
  }
});
