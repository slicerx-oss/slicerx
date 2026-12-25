// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// run.sh from start to summary on a small repository of its own, against stand-ins for cargo and pnpm: what a run says
// when one Rust test binary has a flaky test and a binary that cargo runs after it has a real failure.
import { strict as assert } from 'node:assert'
import { spawnSync } from 'node:child_process'
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { describe, it } from 'node:test'
import { fileURLToPath } from 'node:url'

const here = dirname(fileURLToPath(import.meta.url))

// cargo test over two binaries, printed as cargo prints them. In the first, a::flaky fails and passes when it is run by
// name. The second is LATER: ok, fails (b::broken, by name too), same (it fails as well, in a test with the first one's
// name), crashes (it dies before it names a test) or many (it fails after 14 flaky tests in the first, more names than
// run.sh keeps). Without --no-fail-fast cargo stops at the first binary that fails.
const CARGO = `
[ "$1" = test ] || exit 0
case " $* " in *" --test "*) exit 0 ;; esac
keep=; case " $* " in *" --no-fail-fast "*) keep=1 ;; esac
named=; case " $* " in *" --exact "*) named=" $* " ;; esac
failed=0
binary() { # package test ok|fails|crashes
  if [ -n "$named" ]; then case $named in *" $2 "*) ;; *) echo "test result: ok. 0 passed; 0 failed;"; return ;; esac; fi
  case $3 in
    many) for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14; do echo "test $2$i ... FAILED"; done; echo "test result: FAILED. 0 passed; 14 failed;" ;;
    named) for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14; do echo "test $2$i ... ok"; done; echo "test result: ok. 14 passed; 0 failed;"; return ;;
    ok) echo "test $2 ... ok"; echo "test result: ok. 1 passed; 0 failed;"; return ;;
    fails) echo "test $2 ... FAILED"; echo "---- $2 stdout ----"; echo "test result: FAILED. 0 passed; 1 failed;" ;;
  esac
  failed=$((failed + 1))
  echo "error: test failed, to rerun pass \\\`-p $1 --lib\\\`"
  [ -n "$keep" ] || exit 101
}
if [ "$LATER" = many ]; then
  if [ -n "$named" ]; then named="$named a::flaky "; binary a a::flaky named; else binary a a::flaky many; fi
  binary b b::broken fails
  echo "error: $failed targets failed:"; [ "$failed" = 0 ] && exit 0; exit 101
fi
first=fails; [ -z "$named" ] || first=ok
binary a a::flaky "$first"
if [ "$LATER" = same ]; then binary b a::flaky fails; else binary b b::broken "$LATER"; fi
[ "$failed" = 0 ] && exit 0
[ "$failed" = 1 ] && echo "error: 1 target failed:" || echo "error: $failed targets failed:"
exit 101
`

function run(tier, later) {
  const root = mkdtempSync(join(tmpdir(), 'run-rust-'))
  try {
    const repo = join(root, 'repo'), home = join(root, 'home'), ci = join(root, 'ci')
    const put = (file, text) => { mkdirSync(dirname(file), { recursive: true }); writeFileSync(file, text) }
    // run.sh puts $HOME/.cargo/bin first on PATH
    for (const [name, body] of [['cargo', CARGO], ['pnpm', 'exit 0'], ['docker', 'exit 1']]) {
      put(join(home, '.cargo/bin', name), `#!/usr/bin/env bash\n${body}\n`)
      chmodSync(join(home, '.cargo/bin', name), 0o755)
    }
    put(join(repo, 'Cargo.toml'), '[workspace]\n')
    for (const f of ['packages/core/web/scripts/build-wasm.sh', 'packages/geom/wasm/scripts/build.sh', 'examples/integrator-sample/scripts/integration.mjs']) put(join(repo, f), '')
    const git = (...args) => {
      const r = spawnSync('git', ['-C', repo, '-c', 'user.name=Test', '-c', 'user.email=test@example.com', '-c', 'commit.gpgsign=false', ...args], { encoding: 'utf8' })
      assert.equal(r.status, 0, r.stderr)
      return r.stdout.trim()
    }
    git('init', '-q')
    git('add', '.')
    git('commit', '-q', '-m', 'test: a commit')
    const sha = git('rev-parse', 'HEAD')
    const env = { PATH: process.env.PATH, HOME: home, SX_CI_HOME: ci, SX_CI_REPO: repo, SX_CI_PLATFORM: 'linux', SX_CI_MIN_FREE_GB: '0', LATER: later }
    const r = spawnSync('bash', [join(here, 'run.sh'), tier, sha], { env, encoding: 'utf8' })
    const [log] = readdirSync(join(ci, 'logs'))
    return { status: r.status, out: r.stdout + r.stderr, summary: readFileSync(join(ci, 'logs', log, 'summary.txt'), 'utf8'), green: existsSync(join(ci, 'state/last-green-linux')) }
  } finally { rmSync(root, { recursive: true, force: true }) }
}

describe('run.sh with a flaky Rust test', () => {
  for (const [tier, step] of [['per-merge', 'cargo-test'], ['nightly', 'cargo-workspace']]) {
    it(`${tier}: still runs the later test binaries and fails on what they find`, () => {
      const r = run(tier, 'fails')
      assert.match(r.summary, /^SlicerX CI FAIL/, r.out)
      assert.match(r.summary, new RegExp(`^- ${step}: b::broken$`, 'm'))
      assert.match(r.summary, new RegExp(`^- ${step}: a::flaky \\(UNTRACKED`, 'm'))
      assert.equal(r.status, 1)
      assert.equal(r.green, false)
    })
  }

  it('passes when the flaky test is the only failure', () => {
    const r = run('per-merge', 'ok')
    assert.match(r.summary, /^SlicerX CI PASS/, r.out)
    assert.match(r.summary, /^Flaky \(passed on the rerun\): 1$/m)
    assert.equal(r.green, true)
  })

  it('fails when a later test binary has a real failure of the same name', () => {
    const r = run('per-merge', 'same')
    assert.match(r.summary, /^SlicerX CI FAIL/, r.out)
    assert.match(r.summary, /^- cargo-test: a::flaky$/m)
  })

  it('fails when the flaky tests take up the whole list of names', () => {
    const r = run('per-merge', 'many')
    assert.match(r.summary, /^SlicerX CI FAIL/, r.out)
    assert.equal(r.green, false)
  })

  it('fails when a later test binary crashes without naming a test', () => {
    const r = run('per-merge', 'crashes')
    assert.match(r.summary, /^SlicerX CI FAIL/, r.out)
    assert.equal(r.green, false)
  })
})
