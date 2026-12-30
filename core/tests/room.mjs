// Whole rooms of separate programs, all on this computer: at the host's own, found through a tracker of our own, or with WAY=relay on a relay.
// Run: cargo build -p hole-relay -p hole-core --example room --example tracker --bin hole-relay && node core/tests/room.mjs [part of a test's name]
// ROOM=path to another build of the example. FH=path to the Go program, to meet at its address instead (local mode, never a real one).
import { spawn } from 'child_process'
import { once } from 'events'
import assert from 'assert/strict'
import crypto from 'crypto'
import fs from 'fs'
import net from 'net'
import os from 'os'
import path from 'path'
import readline from 'readline'

const root = path.join(import.meta.dirname, '../..'), only = process.argv[2] || ''
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'rust-room-')), end = process.platform === 'win32' ? '.exe' : '', exe = process.env.ROOM || path.join(root, 'target/debug/examples/room' + end)
let FH = path.join(tmp, 'fh'), relay = null, tracker = null
if (process.env.FH) fs.copyFileSync(process.env.FH, FH)
async function startRelay (at = '127.0.0.1:0') {
  relay = spawn(path.join(root, 'target/debug/hole-relay' + end), ['--listen', at], { stdio: ['ignore', 'pipe', 'inherit'] })
  const [l] = await once(readline.createInterface({ input: relay.stdout }), 'line'); FH = 'http://' + l.match(/127\.0\.0\.1:\d+/)[0]
}
async function startTracker (at = '127.0.0.1:0') {
  tracker = spawn(path.join(root, 'target/debug/examples/tracker' + end), [at], { stdio: ['ignore', 'pipe', 'inherit'] })
  const [l] = await once(readline.createInterface({ input: tracker.stdout }), 'line'); process.env.FILEHOLE_TRACKERS = 'ws://127.0.0.1:1/,' + l; FH = 'here'
}
const stopRelay = async () => { relay.kill('SIGKILL'); await once(relay, 'exit') }
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms))
const [A, B, C] = ['Soggy Lantern', 'Baron von Toast', 'Turbo Moose']
let people = []

// ---------- things to send ----------
let made = 0
function make (sizes) { const dir = path.join(tmp, 'src' + ++made, 'Walrus tapes'); for (const [f, n] of Object.entries(sizes)) { const p = path.join(dir, f); fs.mkdirSync(path.dirname(p), { recursive: true }); fs.writeFileSync(p, crypto.randomBytes(n)) } return dir }
const hash = b => crypto.createHash('sha256').update(b).digest('hex')
const sums = dir => Object.fromEntries(fs.readdirSync(dir, { recursive: true, withFileTypes: true }).filter(f => f.isFile()).map(f => { const p = path.join(f.parentPath, f.name); return [path.relative(dir, p), hash(fs.readFileSync(p))] }).sort())
const list = dir => Object.keys(sums(dir)).map(f => path.join(dir, f))

// ---------- a member in Rust ----------
function rust (args, env = {}) {
  const p = spawn(exe, args, { env: { ...process.env, ...env }, stdio: ['pipe', 'pipe', 'inherit'] }), log = []
  p.stdin.on('error', () => {})
  const say = (c, o = {}) => p.stdin.write(JSON.stringify({ c, ...o }) + '\n')
  readline.createInterface({ input: p.stdout }).on('line', l => log.push(JSON.parse(l)))
  const r = { p, log, say, gone: new Promise(resolve => p.on('exit', resolve)) }
  r.room = async () => { const n = log.length; if (p.exitCode === null) say('room'); for (let i = 0; i < 500; i++) { const x = log.slice(n).find(x => x.e === 'room') || (p.exitCode !== null && log.findLast(x => x.e === 'room')); if (x) return x; await sleep(10) } throw new Error('no answer from Rust') }
  r.until = async (f, ms = 30000) => { let x; for (const t = Date.now(); Date.now() - t < ms; await sleep(40)) { x = await r.room(); const y = f(x); if (y) return y } throw new Error(`Rust never had ${f}\n${JSON.stringify(x, null, 1)}`) }
  r.event = async (what, ms = 20000) => { for (const t = Date.now(); Date.now() - t < ms; await sleep(20)) if (log.some(x => x.e === 'event' && x.event.startsWith(what))) return; throw new Error('Rust never said ' + what) }
  r.link = async name => { const n = log.length; say('link', { name }); for (let i = 0; i < 300; i++) { const x = log.slice(n).find(x => x.e === 'link'); if (x) return x.link; await sleep(10) } }
  // Takes what's offered, and gives the folder it went to once it's all there.
  r.take = async (name, f = () => true) => { const l = await r.until(x => x.loads.find(l => l.incoming && l.name === name && l.state === 'Offered' && f(l))); const folder = path.join(tmp, 'got' + ++made); fs.mkdirSync(folder); say('accept', { id: l.id, folder }); return { id: l.id, folder, state: s => r.until(x => x.loads.find(o => o.id === l.id && o.state === s), 120000) } }
  people.push(r); return r
}
// Stands in for Tor: speaks SOCKS5, wants a name and password, and keeps note of who asked for what.
async function fakeTor () {
  const seen = [], tor = net.createServer(c => { let step = 0, who = ''; c.on('error', () => {}); c.on('data', d => {
    if (step === 0) { assert.deepEqual([...d], [5, 1, 2]); step = 1; return c.write(Buffer.from([5, 2])) }
    if (step === 1) { who = d.subarray(2, 2 + d[1]).toString(); step = 2; return c.write(Buffer.from([1, 0])) }
    if (step === 2) { step = 3; const host = d.subarray(5, 5 + d[4]).toString(), port = d.readUInt16BE(5 + d[4]); seen.push([who, host]); const o = net.connect(port, host, () => { c.write(Buffer.from([5, 0, 0, 1, 0, 0, 0, 0, 0, 0])); c.removeAllListeners('data'); c.pipe(o); o.pipe(c) }); o.on('error', () => c.destroy()) }
  }) })
  tor.listen(0, '127.0.0.1'); await once(tor, 'listening'); const env = { TOR: '1', FILEHOLE_TOR: '127.0.0.1:' + tor.address().port }

  return { seen, env, close: () => tor.close() }
}

const rustHost = async (env, ...names) => { const r = rust(['host', FH, A, ...names], env); await r.until(x => x.stage === 'inside'); r.say('open'); await r.until(x => x.link === 'Open'); return r }

const SIZES = { 'one.bin': 3e6 + 7, 'deep/er/two é 🦙.bin': 9e6, 'deep/empty.txt': 0, 'tiny.bin': 11 }

// A guest through its own link, let in once both see the same code.
async function join (h, name, env = {}, wait = 30000, up = r => r) {
  const g = await up(rust(['join', await h.link(name)], env)), seen = await g.until(x => x.stage.code && x.stage, wait), k = await h.until(x => x.knocks.find(k => k.name === name))
  assert.ok(k.codes.includes(seen.code) && k.codes.length === 4); h.say('letin', { key: k.key, code: seen.code }); await g.until(x => x.stage === 'inside' && x.me === name); return g
}
const arrived = async (h, id) => h.until(x => x.loads.find(l => l.id === id && l.to.every(t => t[1] === 'Done')), 60000)
const arrivedAt = (h, state) => h.until(x => x.loads[0]?.to[0][1] === state)
const sent = async h => (await h.until(x => x.loads.findLast(l => !l.incoming))).id

const tests = {
  async 'three in a room: codes, direct, chat, folders, passing pieces on, asking, the end' () {
    const h = await rustHost({}, B, C), g = await join(h, B), r = rust(['join', await h.link('')])
    await r.until(x => x.stage.names); r.say('pick', { name: C }); const w = await r.until(x => x.stage.code && x.stage), k = await h.until(x => x.knocks[0]); assert.ok(k.codes.includes(w.code)); h.say('letin', { key: k.key, code: w.code })
    for (const x of [h, g, r]) await x.until(x => x.allDirect && x.people.length === 3 && x.people.every(p => p.here)); await h.until(x => x.link === 'Shut')
    g.say('say', { text: 'And from\nRust 🦀\u202e' }); for (const x of [h, r]) await x.until(x => x.chat.some(l => l[0] === B && !l[1] && l[2] === 'And from\nRust 🦀'))
    const dir = make({ ...SIZES, 'big.bin': 150e6 }); h.say('send', { paths: [dir], to: [B, C], note: 'here you go' }); const [t, u] = await Promise.all([g.take('Walrus tapes'), r.take('Walrus tapes')])
    let up = 0; const id = await sent(h), watch = (async () => { while ((await r.room()).loads.find(l => l.id === u.id)?.state !== 'Done') { up = Math.max(up, (await r.room()).people.find(p => p.name === B).up); await sleep(10) } })()
    await Promise.all([t.state('Done'), u.state('Done'), watch]); await arrived(h, id); for (const x of [t, u]) assert.deepEqual(sums(path.join(x.folder, 'Walrus tapes')), sums(dir)); console.log(`      passed on between guests at up to ${(up / 1e6).toFixed(0)} MB/s`)
    const one = make({ 'just one.bin': 7e6 }); r.say('ask', { from: B, note: 'the goose photo' }); const a = await g.until(x => x.asks.find(a => a.who === C && !a.mine)); assert.equal(a.note, 'the goose photo')
    g.say('send', { paths: list(one), to: [C], note: '' }); const v = await r.take('just one.bin'); await v.state('Done'); await r.until(x => !x.asks.length); assert.deepEqual(sums(v.folder), sums(one))
    r.say('leave'); await r.gone; await h.until(x => !x.people.find(p => p.name === C)?.here); await h.event(`Left("${C}`); assert.ok(!h.log.some(x => x.event?.startsWith('Fell'))); h.say('end'); await g.until(x => x.stage.over); await h.gone; const last = h.log.findLast(x => x.e === 'room'); assert.ok(!last.people.length && !last.loads.length && !last.chat.length && !last.me)
  },

  async 'pause, stop, refuse, limit, padding' () {
    const h = await rustHost({}, B), g = await join(h, B); await h.until(x => x.allDirect)
    h.say('padding', { on: true }); h.say('limit', { n: 3e6 }); const dir = make({ 'slow.bin': 20e6 }); h.say('send', { paths: list(dir), to: [B], note: '' }); const got = await g.take('slow.bin')
    const id = (await h.until(x => x.loads.find(l => l.state === 'Moving' && l.done > 1e6 && l.padded))).id, from = (await h.room()).loads[0].done, t0 = Date.now(); await sleep(2500)
    const rate = ((await h.room()).loads[0].done - from) / (Date.now() - t0) * 1000; assert.ok(rate < 3.6e6 && rate > 1.5e6, `limited to 3 MB/s, went at ${rate}`)
    h.say('pause', { id, on: true }); await h.until(x => x.loads[0].state === 'Paused'); await g.until(x => x.loads[0].state === 'Paused'); await sleep(300); const at = (await h.room()).loads[0].done; await sleep(1500); assert.ok((await h.room()).loads[0].done - at < 1e6)
    h.say('pause', { id, on: false }); h.say('limit', { n: 0 }); await arrived(h, id); await got.state('Done'); assert.deepEqual(sums(got.folder), sums(dir)); assert.equal((await h.room()).loads[0].done, 20e6)
    h.say('limit', { n: 2e6 }); g.say('send', { paths: list(dir), to: [A], note: '' }); const t = await h.take('slow.bin'); await h.until(x => x.loads.find(l => l.id === t.id && l.done > 1e6)); h.say('stop', { id: t.id }); await t.state('Stopped'); assert.deepEqual(fs.readdirSync(t.folder), [])
    h.say('limit', { n: 0 }); g.say('send', { paths: list(make({ 'no.bin': 1000 })), to: [A], note: '' }); const n = await h.until(x => x.loads.find(l => l.name === 'no.bin')); h.say('refuse', { id: n.id }); await h.until(x => !x.loads.some(l => l.name === 'no.bin'))
  },

  async 'a sender that vanishes and comes back with the same files' () {
    const h = await rustHost({}, B, C), s = rust(['join', await h.link(B)]); const k = await h.until(x => x.knocks[0]), w = await s.until(x => x.stage.code && x.stage); h.say('letin', { key: k.key, code: w.code }); await s.until(x => x.stage === 'inside'); h.say('limit', { n: 4e6 })
    const dir = make({ 'one.bin': 10e6, 'two.bin': 15e6 }); s.say('send', { paths: [dir], to: [A], note: '' }); const t = await h.take('Walrus tapes'); await h.until(x => x.loads[0].done > 9e6)
    s.p.kill('SIGKILL'); await t.state('Waiting'); await h.event(`Fell("${B}`, 90000); const had = (await h.room()).loads[0].done; assert.ok(had > 8e6, `kept ${had}`)
    h.say('open'); await h.until(x => x.link === 'Open'); const s2 = rust(['join', await h.link(B)]); const k2 = await h.until(x => x.knocks[0]), w2 = await s2.until(x => x.stage.code && x.stage); h.say('letin', { key: k2.key, code: w2.code }); await s2.until(x => x.stage === 'inside')
    s2.say('padding', { on: true }); s2.say('send', { paths: [dir], to: [A], note: '' }); h.say('limit', { n: 0 }); await t.state('Done'); assert.deepEqual(sums(path.join(t.folder, 'Walrus tapes')), sums(dir)); const all = (await h.room()).loads; assert.equal(all.length, 1); assert.ok(all[0].done === all[0].size)
  },

  async 'hidden: a host who only hides its address: nobody connects directly to it' () {
    const h = await rustHost({ HIDING: '1' }, B), g = await join(h, B); await sleep(1500); const [x, y] = [await h.room(), await g.room()]
    assert.ok(x.hiding && !x.stealth && !x.people.some(p => p.direct) && !y.people.some(p => p.direct)); const dir = make({ 'far.bin': 5e6 }); h.say('send', { paths: list(dir), to: [B], note: '' }); const t = await g.take('far.bin'); await t.state('Done'); assert.deepEqual(sums(t.folder), sums(dir))
  },

  async 'the wrong one of the four keeps them out' () {
    const h = await rustHost({}, B), g = rust(['join', await h.link(B)]), seen = await g.until(x => x.stage.code && x.stage), k = await h.until(x => x.knocks[0])
    h.say('letin', { key: k.key, code: k.codes.find(c => c !== seen.code) }); await h.until(x => /isn’t the code/.test(x.notice)); await sleep(800); assert.notEqual((await g.room()).stage, 'inside'); assert.ok(!(await h.room()).people.find(p => p.name === B).here)
  },

  async 'someone new under an old name doesn’t get what was meant for the other' () {
    const h = await rustHost({}, B), g = await join(h, B); h.say('send', { paths: list(make({ 'for the first.bin': 3e6 })), to: [B], note: '' }); await g.until(x => x.loads.some(l => l.incoming)); await arrivedAt(h, 'Offered')
    g.p.kill('SIGKILL'); await h.until(x => !x.people.find(p => p.name === B)?.here); h.say('open'); await h.until(x => x.link === 'Open'); const n = await join(h, B)
    await h.until(x => /Someone new came in as/.test(x.notice)); await sleep(1500); assert.ok(!(await n.room()).loads.length); assert.equal((await h.room()).loads[0].to[0][1], 'Waiting')
    h.say('send', { paths: list(make({ 'for the second.bin': 1e6 })), to: [B], note: '' }); const t = await n.take('for the second.bin'); await t.state('Done'); assert.equal((await n.room()).loads.length, 1)
  },

  async 'hidden: stealth: everything goes through the link, nobody connects directly' () {
    const h = await rustHost({ STEALTH: '1' }, B, C), r = await join(h, C); await r.until(x => x.stealth && x.hiding && x.padding); const g = await join(h, B)
    const dir = make({ 'quiet.bin': 12e6 }); h.say('send', { paths: list(dir), to: [B, C], note: '' }); const [t, u] = await Promise.all([r.take('quiet.bin'), g.take('quiet.bin')]); await arrived(h, await sent(h))
    for (const x of [t, u]) { await x.state('Done'); assert.deepEqual(sums(x.folder), sums(dir)) } const x = await h.room(); assert.ok(x.people.every(p => !p.direct && p.hides) && x.loads[0].padded && x.link === 'Open'); await h.until(x => /nobody new can come in/.test(x.notice))
  },

  async 'a crash leaves nothing anyone can read, and the next save clears it away' () {
    const h = await rustHost({}, B), g = await join(h, B); h.say('limit', { n: 5e6 }); const dir = path.join(tmp, 'plain'); fs.mkdirSync(dir); fs.writeFileSync(path.join(dir, 'goose.txt'), 'the goose photo '.repeat(1e6))
    h.say('send', { paths: list(dir), to: [B], note: '' }); const t = await g.take('goose.txt'); await g.until(x => x.loads[0].done > 6e6); g.p.kill('SIGKILL'); await g.gone
    const left = Object.keys(sums(t.folder)); assert.ok(left.length === 2 && left.every(f => /^filehole-[a-z2-7]{12}[\\/](lock|0-0)$/.test(f)), left.join()); assert.ok(!fs.readFileSync(path.join(t.folder, left.find(f => f.endsWith('0-0')))).includes('goose'))
    h.say('limit', { n: 0 }); h.say('open'); await h.until(x => x.link === 'Open'); const n = await join(h, B); h.say('send', { paths: list(dir), to: [B], note: '' }); const l = await n.until(x => x.loads.find(l => l.state === 'Offered')); n.say('accept', { id: l.id, folder: t.folder }); await n.until(x => x.loads.find(o => o.id === l.id && o.state === 'Done'))
    assert.deepEqual(sums(t.folder), sums(dir)); assert.deepEqual(fs.readdirSync(t.folder), ['goose.txt'])
  },

  async 'closes when done: the one who receives, then the host, and nobody is cut off' () {
    const h = await rustHost({}, B, C), g = await join(h, B), r = await join(h, C); await g.until(x => x.allDirect && x.people.every(p => p.here)); for (const x of [h, g]) x.say('whendone', { on: true }); await sleep(12500); assert.equal((await g.room()).stage, 'inside', 'nothing has arrived yet')
    const dir = make({ 'one.bin': 5e6 }), long = make({ 'long.bin': 90e6 }); g.say('limit', { n: 0 }); r.say('limit', { n: 3e6 }); r.say('send', { paths: list(long), to: [B], note: '' }); const l = await g.take('long.bin')
    h.say('send', { paths: list(dir), to: [B], note: '' }); const t = await g.take('one.bin'); await t.state('Done'); await h.until(x => x.closing); h.say('whendone', { on: false }); await h.until(x => !x.closing); h.say('whendone', { on: true }); await sleep(11000); assert.equal((await h.room()).stage, 'inside', 'changed their mind')
    h.say('send', { paths: list(make({ 'two.bin': 1000 })), to: [B], note: '' }); await (await g.take('two.bin')).state('Done'); await h.event('AllDone'); await h.gone; assert.equal((await g.room()).stage, 'inside', 'its own transfer is still going')
    await l.state('Done'); await g.event('AllDone'); await g.gone; assert.deepEqual(sums(l.folder), sums(long)); assert.deepEqual(sums(t.folder), sums(dir))
  },

  async 'the link opens however early it’s asked for' () {
    for (let i = 0; i < 15; i++) { const h = rust(['host', FH, A, B]); h.say('open'); await h.until(x => x.link === 'Open'); h.say('end'); await h.gone }
  },

  async 'here: nobody else is needed, and hiding is refused, not faked' () {
    const h = await rustHost({}, B, C), g = await join(h, B), l = await h.link(C); assert.match(l, /^filehole:#k=[\w-]{43}&d=[\w-]{22}&/)
    const no = rust(['join', l, 'hide']); await no.gone; assert.match(no.log[0].why, /shows them your address/); const no2 = rust(['host', FH, A, B], { STEALTH: '1' }); await no2.gone; assert.match(no2.log[0].why, /can’t be hidden/)
    // The tracker is gone. Those in the room don't notice.
    tracker.kill('SIGKILL'); await once(tracker, 'exit'); g.say('say', { text: 'who needs it' }); await h.until(x => x.chat.some(l => l[2] === 'who needs it'))
    await startTracker(process.env.FILEHOLE_TRACKERS.match(/([\d.]+:\d+)\/$/)[1]); const r = await join(h, C); r.say('say', { text: 'found it' }); await g.until(x => x.chat.some(l => l[2] === 'found it'))
    h.say('end'); for (const x of [g, r]) { await x.until(x => x.stage.over); await x.gone } await h.gone
    const late = rust(['join', l]); await sleep(4000); assert.equal((await late.room()).stage, 'connecting')
  },

  async 'here: the other trackers are only asked when the first ones don’t answer' () {
    const was = process.env.FILEHOLE_TRACKERS, [, real] = was.split(','); process.env.FILEHOLE_TRACKERS = `ws://127.0.0.1:1/,ws://127.0.0.1:2/,${real}`; const t = Date.now()
    try { const h = await rustHost({}, B); assert.ok(Date.now() - t > 7000); const g = await join(h, B); await g.until(x => x.allDirect) } finally { process.env.FILEHOLE_TRACKERS = was }
  },

  async 'here: found through Tor, or not at all' () {
    const { seen, env, close } = await fakeTor()
    const h = await rustHost(env, B), g = await join(h, B, env); await g.until(x => x.allDirect); assert.ok(seen.length >= 2 && new Set(seen.map(s => s[0])).size === seen.length, 'a way of its own for each')
    const no = rust(['host', FH, A], { TOR: '1', FILEHOLE_TOR: '127.0.0.1:1' }); await no.gone; assert.match(no.log[0].why, /(Tor isn’t running at the address)/)
    close()
  },

  async 'hidden: through Tor to a relay: nobody connects directly, without having to ask for that' () {
    const { seen, env, close } = await fakeTor(), h = await rustHost(env, B); h.say('hiding', { on: false }); const g = await join(h, B); await sleep(2500)
    assert.ok(seen.length, 'went through Tor'); for (const x of [h, g]) { const r = await x.room(); assert.equal(r.allDirect, false); assert.ok(r.people.every(p => !p.direct), JSON.stringify(r.people)) }
    const dir = make({ 'one.bin': 3e6 }); h.say('send', { paths: list(dir), to: [B], note: '' }); const got = await g.take('one.bin'); await got.state('Done'); assert.deepEqual(sums(got.folder), sums(dir))
    const h2 = await rustHost({}, B), g2 = await join(h2, B, env); g2.say('hiding', { on: false }); await sleep(2500); assert.ok((await h2.room()).people.every(p => !p.direct)); close()
  },

  // The real Tor and the real trackers: `node core/tests/room.mjs world`
  async 'world: found through the Tor inside, on the real network' () {
    const at = path.join(tmp, 'tor'), env = { TOR: '1', TMPDIR: at, TEMP: at, TMP: at }; fs.mkdirSync(at); const h = rust(['host', FH, A, B], env)
    const up = async r => { for (;;) { try { await r.room(); return r } catch (e) { if (r.p.exitCode !== null) throw e } } } // quiet until Tor knows the network
    await up(h); await h.until(x => x.stage === 'inside', 130000); assert.equal(fs.readdirSync(at).filter(f => f.startsWith('filehole-tor-')).length, 1); h.say('open'); await h.until(x => x.link === 'Open', 60000)
    const g = await join(h, B, env, 180000, up); await g.until(x => x.allDirect, 60000); const dir = make({ 'one.bin': 3e6 }); h.say('send', { paths: list(dir), to: [B], note: '' }); const got = await g.take('one.bin'); await got.state('Done'); assert.deepEqual(sums(got.folder), sums(dir))
    h.say('end'); await Promise.all([h.gone, g.gone]); assert.deepEqual(fs.readdirSync(at).filter(f => f.startsWith('filehole-tor-')), [], 'nothing of Tor is left')
  },

  async 'here: a link that names another door gets nowhere' () {
    const h = await rustHost({}, B), l = await h.link(B), g = rust(['join', l.replace(/&d=[\w-]{22}/, '&d=' + 'A'.repeat(22))]); await sleep(5000); assert.equal((await g.room()).stage, 'connecting'); assert.ok(!(await h.room()).knocks.length)
  },

  async 'here: the room ends with the person who opened it, once what others still send has arrived' () {
    const h = await rustHost({}, B, C), g = await join(h, B), r = await join(h, C); await g.until(x => x.allDirect && x.people.every(p => p.here)); g.say('limit', { n: 2e6 }); const dir = make({ 'between guests.bin': 160e6 })
    g.say('send', { paths: list(dir), to: [C], note: '' }); const t = await r.take('between guests.bin'); await r.until(x => x.loads[0].done > 2e6); h.p.kill('SIGKILL'); const at = Date.now()
    await t.state('Done'); assert.ok(Date.now() - at > 62000, 'it was still going when the room would have ended'); assert.deepEqual(sums(t.folder), sums(dir)); for (const x of [g, r]) { await x.until(x => /fell out of window/.test(x.stage.over)); await x.gone }
  },

  async 'relay: it’s restarted in the middle, and everyone finds each other again' () {
    const h = await rustHost({ HIDING: '1' }, B, C), g = await join(h, B), r = await join(h, C); h.say('limit', { n: 3e6 }); await g.until(x => x.people.every(p => p.here))
    const dir = make({ 'long.bin': 15e6 }); h.say('send', { paths: list(dir), to: [B], note: '' }); const t = await g.take('long.bin'); await g.until(x => x.loads[0].done > 3e6)
    const at = FH.slice(7); await stopRelay(); await sleep(1500); await startRelay(at)
    await t.state('Done'); assert.deepEqual(sums(t.folder), sums(dir)); assert.equal((await h.room()).loads.length, 1)
    r.say('say', { text: 'still here' }); for (const x of [h, g]) await x.until(x => x.chat.some(l => l[2] === 'still here'))
  },

  async 'relay: someone put out stays out, and the rest carry on' () {
    const h = await rustHost({ HIDING: '1' }, B, C), g = await join(h, B), r = await join(h, C); h.say('remove', { name: B }); await g.until(x => x.stage.over); await g.gone
    await sleep(2000); r.say('say', { text: 'gone?' }); await h.until(x => x.chat.some(l => l[2] === 'gone?')); assert.ok(!(await r.room()).people.some(p => p.name === B)); h.say('end'); await r.until(x => x.stage.over); await r.gone; await h.gone
  }
}

let failed = 0
const way = process.env.WAY || 'here' // here: at the host's own computer. relay: on a relay
if (only === 'world') FH = 'here'; else if (process.env.FH) ; else if (way === 'relay') await startRelay(); else await startTracker()
for (const [name, run] of Object.entries(tests)) {
  if (!name.includes(only) || (name.startsWith('relay:') && !relay) || (name.startsWith('here:') && !tracker) || (name.startsWith('hidden:') && tracker) || (name.startsWith('world:') && only !== 'world')) continue
  const t = Date.now()
  try { await run(); console.log('ok  ', name, `(${Date.now() - t} ms)`) } catch (e) { failed++; console.log('FAIL', name, '\n', e.stack.split('\n').slice(0, 60).join('\n')) }
  for (const p of people.splice(0)) { await p.close?.().catch(() => {}); p.p.kill(); await p.gone }
}
if (relay) await stopRelay()
tracker?.kill()
fs.rmSync(tmp, { recursive: true, force: true })
process.exit(failed ? 1 : 0)
