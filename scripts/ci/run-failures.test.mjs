// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// run.sh reads failing test names and the files to rerun out of a step's log. Test tools color their output even into a
// file, so these run run.sh's own failures_of and failed_test_files on a colored vitest log, and check that a test
// eval's own scorecard lines that start with FAIL are not taken for failing tests.
import { strict as assert } from 'node:assert'
import { spawnSync } from 'node:child_process'
import { mkdtempSync, readFileSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { describe, it } from 'node:test'
import { fileURLToPath } from 'node:url'

const here = dirname(fileURLToPath(import.meta.url))
const source = readFileSync(join(here, 'run.sh'), 'utf8')

// One function of run.sh, from its first line to the closing brace at the start of a line.
function fn(name) {
  const start = source.search(new RegExp(`^${name}\\(\\) \\{`, 'm'))
  assert.ok(start >= 0, `run.sh has no ${name}`)
  const rest = source.slice(start)
  const oneLine = rest.indexOf('\n') > rest.indexOf('; }') && rest.indexOf('; }') >= 0
  const end = oneLine ? rest.indexOf('\n') : rest.search(/^\}/m) + 1
  return rest.slice(0, end)
}

const ESC = '\x1b'
const red = (s) => `${ESC}[31m${s}${ESC}[39m`
const failTag = `${ESC}[41m${ESC}[1m FAIL ${ESC}[22m${ESC}[49m`
const dim = (s) => `${ESC}[2m${s}${ESC}[22m`

// A step log as pnpm writes it: each line led by "<dir> test: ", vitest's FAIL and × in color, and an eval's own
// scorecard, which prints FAIL for a case it scored, in the same output.
const coloredLog = [
  `packages/app test:  ${red('❯')} test/build-evals.test.ts ${dim('(92 tests | 2 failed)')}`,
  `packages/app test: ${ESC}[22m${ESC}[39mFAIL     lip-case        turns FAIL (nudge (none))  ops FAIL (none of geom.extrude)`,
  `packages/app test: ${red(`     ${red('×')} lip-case scores as it did live`)} 367ms`,
  `packages/app test: ${failTag} test/build-evals.test.ts${dim(' > ')}recorded replies${dim(' > ')}lip-case scores as it did live`,
  `packages/app test: ${failTag} test/build-evals.test.ts${dim(' > ')}recorded replies${dim(' > ')}replays after a sketch was left`,
  `packages/core test: ${failTag} src/merge.spec.ts${dim(' > ')}keeps order`,
  `packages/app test: ${dim('      Tests ')} ${red('2 failed')} | 6233 passed`,
].join('\n')

function run(fnName, log) {
  const dir = mkdtempSync(join(tmpdir(), 'run-failures-'))
  const file = join(dir, 'step.log')
  writeFileSync(file, `${log}\n`)
  const script = [fn('plain_log'), fn('failed_test_files'), fn('failures_of'), `${fnName} "$1"`].join('\n')
  const r = spawnSync('bash', ['-c', script, 'run', file], { encoding: 'utf8' })
  assert.equal(r.status, 0, r.stderr)
  return r.stdout.split('\n').filter(Boolean)
}

describe('run.sh reading a colored vitest log', () => {
  it('finds each failing test file to rerun, with its package', () => {
    assert.deepEqual(run('failed_test_files', coloredLog), ['packages/app test/build-evals.test.ts', 'packages/core src/merge.spec.ts'])
  })

  it('names the failing tests, and not the eval scorecard lines that start with FAIL', () => {
    const names = run('failures_of', coloredLog)
    assert.deepEqual(names.filter((n) => !n.startsWith('× ')), [
      'test/build-evals.test.ts > recorded replies > lip-case scores as it did live',
      'test/build-evals.test.ts > recorded replies > replays after a sketch was left',
      'src/merge.spec.ts > keeps order',
    ])
    assert.ok(!names.some((n) => n.includes('turns FAIL')), names.join('\n'))
  })

  it('reads the same log without colors the same way', () => {
    const plain = coloredLog.replace(/\x1b\[[0-9;]*[A-Za-z]/g, '')
    assert.deepEqual(run('failed_test_files', plain), run('failed_test_files', coloredLog))
    assert.deepEqual(run('failures_of', plain), run('failures_of', coloredLog))
  })
})
