// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// remote.sh and its lock, one run at a time per remote, against stand-ins for git, sleep and the remote's shell.
import { strict as assert } from 'node:assert'
import { spawnSync } from 'node:child_process'
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { describe, it } from 'node:test'
import { fileURLToPath } from 'node:url'

const here = dirname(fileURLToPath(import.meta.url))

const STUBS = {
  git: 'exit 0',
  mktemp: ': > "$STUBS/bundle"; echo "$STUBS/bundle"',
  // $STUBS/waits counts the waits; the run that holds the lock ends at wait number $ENDS_AT
  sleep: 'n=0; [ ! -e "$STUBS/waits" ] || read -r n < "$STUBS/waits"; echo $((n + 1)) > "$STUBS/waits"; [ $((n + 1)) -ne "$ENDS_AT" ] || { rm -rf "$LOCK"; echo "the other run ended" >> "$STUBS/log"; }',
  remote: 'echo remote >> "$STUBS/log"; cat > /dev/null; echo "SlicerX CI PASS: test"',
}

// remote.sh for the remote "box", whose lock is held by the process `pid` when there is one
function run({ pid, endsAt = 0 }) {
  const root = mkdtempSync(join(tmpdir(), 'remote-'))
  try {
    const bin = join(root, 'bin'), lock = join(root, 'ci/state/remote-box.lock')
    mkdirSync(bin)
    for (const [name, body] of Object.entries(STUBS)) {
      writeFileSync(join(bin, name), `#!/usr/bin/env bash\n${body}\n`)
      chmodSync(join(bin, name), 0o755)
    }
    if (pid) {
      mkdirSync(lock, { recursive: true })
      writeFileSync(join(lock, 'pid'), `${pid}\n`)
    }
    const env = { ...process.env, PATH: `${bin}:${process.env.PATH}`, STUBS: root, LOCK: lock, ENDS_AT: String(endsAt), SX_CI_HOME: join(root, 'ci'), SX_CI_REMOTE_box: 'remote', SX_CI_NOTIFY: '' }
    const r = spawnSync('bash', [join(here, 'remote.sh'), 'box', 'nightly', 'abc'], { env, encoding: 'utf8', input: '' })
    const lines = (f) => (existsSync(join(root, f)) ? readFileSync(join(root, f), 'utf8').trim().split('\n') : [])
    return { status: r.status, out: r.stdout + r.stderr, log: lines('log'), waits: Number(lines('waits')[0] ?? 0), locked: existsSync(lock) }
  } finally { rmSync(root, { recursive: true, force: true }) }
}

describe('remote.sh', () => {
  it('waits for the run before it, however long that one takes', () => {
    const r = run({ pid: process.pid, endsAt: 730 })
    assert.deepEqual(r.log, ['the other run ended', 'remote', 'remote'], r.out)
    assert.equal(r.waits, 730)
    assert.equal(r.status, 0, r.out)
    assert.equal(r.locked, false)
  })

  it('takes over the lock of a run that was killed', () => {
    const { pid } = spawnSync('true')
    const r = run({ pid })
    assert.deepEqual(r.log, ['remote', 'remote'], r.out)
    assert.equal(r.waits, 1)
    assert.equal(r.locked, false)
  })
})
