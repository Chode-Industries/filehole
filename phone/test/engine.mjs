// The phone's engine in a real room: one opens it, one joins, files go both ways, a third takes a file from the second after the phone has moved it away.
//   cargo build -p hole-core --example tracker && node phone/test/engine.mjs PROGRAM [ARGS...]     PROGRAM is the engine, or something that runs it
import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { once } from 'node:events'
import dns from 'node:dns/promises'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import readline from 'node:readline'
import crypto from 'node:crypto'
const root = path.join(import.meta.dirname, '../..'), engine = process.argv.slice(2), tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'phone-')), sleep = ms => new Promise(r => setTimeout(r, ms))
const ok = s => console.log('ok  ', s), sum = f => crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex'), all = []
const tracker = spawn(path.join(root, 'target/debug/examples/tracker')), [at] = await once(readline.createInterface({ input: tracker.stdout }), 'line')
all.push(tracker)
const LOCAL = at.replace('127.0.0.1', 'localhost')
export function phone() {
  const p = spawn(engine[0], engine.slice(1), { env: { PATH: process.env.PATH, FILEHOLE_TRACKERS: LOCAL + ',' + LOCAL, FILEHOLE_NO_ROUTER: '1' }, stdio: ['pipe', 'pipe', 'inherit'] }), me = { p, room: null, heard: [], asked: [], folder: fs.mkdtempSync(path.join(tmp, 'f-')) }
  all.push(p)
  me.say = (c, o = {}) => p.stdin.write(JSON.stringify({ c, ...o }) + '\n')
  readline.createInterface({ input: p.stdout }).on('line', async l => { l = JSON.parse(l)
    if (l.e === 'room') me.room = l; else if (l.e === 'find') { me.asked.push(l.name); me.say('found', { n: l.n, list: l.name === 'localhost' ? ['127.0.0.1'] : [] }) } else me.heard.push(l) })
  p.on('exit', (c, s) => { me.exit = s || c })
  me.until = async (what, f, ms = 60000) => { for (const t = Date.now(); Date.now() - t < ms; await sleep(30)) { const v = f(me.room || {}); if (v) return v } throw new Error(`waited too long for ${what}: ${JSON.stringify(me.room)} ${JSON.stringify(me.heard)} exit ${me.exit}`) }
  me.next = e => me.until(e, () => { const i = me.heard.findIndex(h => h.e === e); return i >= 0 && me.heard.splice(i, 1)[0] })
  me.say('here', { list: Object.values(os.networkInterfaces()).flat().map(a => a.address.split('%')[0]) })
  return me
}
try {
  const a = phone(), b = phone(), c = phone()
  a.say('name', { n: 1, taken: [] }); const n = await a.next('name'); assert(n.name.length > 3); ok('a made-up name: ' + n.name)
  a.p.stdin.write('nonsense\n{"c":5}\n[]\n')
  a.say('start', { me: 'Soggy Lantern', others: ['Baron von Toast', 'Damp Colonel'], link: '', relay: '', hide: false, tor: false })
  await a.until('the room', r => r.stage?.at === 'inside' && r.link === 'Open')
  assert(a.asked.includes('localhost')); ok('opened a room, and asked the app for names')
  const come = async (who, name) => {
    a.say('link', { name }); const l = await a.next('link'); assert(l.link.startsWith('filehole:'))
    who.say('start', { link: l.link, hide: false, tor: false })
    const code = (await who.until('the code', r => r.stage?.at === 'door' && r.stage)).code
    const k = await a.until('the knock', r => r.knocks?.[0]); assert(k.codes.includes(code)); a.say('letin', { key: k.key, code })
    await who.until('getting in', r => r.stage?.at === 'inside' && r.people.filter(p => p.here).length > 1)
  }
  await come(b, 'Baron von Toast'); await come(c, 'Damp Colonel')
  await b.until('a direct line', r => r.people.every(p => p.me || p.direct)); ok('two came in with codes, all direct')
  const big = path.join(tmp, 'big one.bin'), dir = path.join(tmp, 'pictures'); fs.writeFileSync(big, crypto.randomBytes(20e6)); fs.mkdirSync(path.join(dir, 'lake'), { recursive: true })
  fs.writeFileSync(path.join(dir, 'a.txt'), 'a'); fs.writeFileSync(path.join(dir, 'lake/b.txt'), 'bb'); fs.writeFileSync(path.join(dir, 'empty'), '')
  const take = async (who, name) => { const l = await who.until('an offer', r => r.loads.find(l => l.in && l.state === 'Offered' && l.name === name)); who.say('accept', { id: l.id, folder: who.folder }); return l.id }
  const done = (who, id) => who.until('it all', r => r.loads.find(l => l.id === id)?.state === 'Done')
  a.say('send', { paths: [big], to: ['Baron von Toast', 'Damp Colonel'], note: 'hi' })
  const t = Date.now(), x = await take(b, 'big one.bin'); await done(b, x); ok(`20 MB arrived in ${Date.now() - t} ms`)
  assert.equal(sum(path.join(b.folder, 'big one.bin')), sum(big)); assert.deepEqual(fs.readdirSync(b.folder), ['big one.bin'])
  fs.renameSync(path.join(b.folder, 'big one.bin'), path.join(tmp, 'moved')); ok('the phone moved its copy away')
  const y = await take(c, 'big one.bin'); await done(c, y); assert.equal(sum(path.join(c.folder, 'big one.bin')), sum(big)); ok('the third still got all of it')
  b.say('send', { paths: [dir], to: ['Soggy Lantern'], note: '' }); const z = await take(a, 'pictures'); await done(a, z)
  assert.equal(fs.readFileSync(path.join(a.folder, 'pictures/lake/b.txt'), 'utf8'), 'bb'); assert(fs.existsSync(path.join(a.folder, 'pictures/empty'))); ok('a folder went back')
  b.say('say', { text: 'got it <b>' }); await a.until('the words', r => r.chat.some(l => l[2] === 'got it <b>')); ok('words')
  c.p.stdin.end(); await a.until('them gone', r => r.people.some(p => p.name === 'Damp Colonel' && !p.here)); await c.until('its end', () => c.exit === 0); ok('an app that disappears leaves the room, and its engine ends')
  a.p.stdin.end(); await b.until('the end', r => r.stage?.at === 'over'); await b.until('its end', () => b.exit === 0); await a.until('its end', () => a.exit === 0); ok('the host’s app disappearing ends the room for everyone')
  console.log('all fine')
} finally { for (const p of all) p.kill(); fs.rmSync(tmp, { recursive: true, force: true }) }
process.exit()
