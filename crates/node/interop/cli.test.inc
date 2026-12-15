import assert from 'node:assert/strict';
import { run, VERSION } from 'komnet';

assert.match(VERSION,/^\d+\.\d+\.\d+$/);
assert.equal(await run(['--version']),0);
assert.equal(await run(['unknown-command']),2);
