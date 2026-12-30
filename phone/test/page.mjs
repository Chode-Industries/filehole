// The app's screens in real Chrome, with the phone's real engine behind them: one opens a room, one joins with the link, files go across.
// This file stands in for the Java side. SHOTS=folder keeps pictures. Needs playwright-core and Chrome (set CHROME if it's somewhere else).
//   cargo build -p hole-core --example tracker && node phone/test/page.mjs PROGRAM [ARGS...]     PROGRAM is the engine, or something that runs it
import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { once } from 'node:events'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import readline from 'node:readline'
import { createRequire } from 'node:module'
const { chromium } = createRequire(path.join(process.cwd(), 'x'))(process.env.PLAYWRIGHT || 'playwright-core')
const root = path.join(import.meta.dirname, '../..'), engine = process.argv.slice(2), tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'page-')), sleep = ms => new Promise(r => setTimeout(r, ms)), ok = s => console.log('ok  ', s), all = []
const tracker = spawn(path.join(root, 'target/debug/examples/tracker')), [at] = await once(readline.createInterface({ input: tracker.stdout }), 'line'); all.push(tracker)
const T = at.replace('127.0.0.1', 'localhost'), html = fs.readFileSync(path.join(root, 'phone/app/page/index.html'), 'utf8').replace("'LOGO'", "'data:image/svg+xml;base64," + fs.readFileSync(path.join(root, 'phone/app/page/logo.svg')).toString('base64') + "'")
const chrome = await chromium.launch({ executablePath: process.env.CHROME || '/usr/bin/google-chrome', args: ['--no-sandbox'] })
let wrong = []
const phone = async () => {
  const me = { links: [], folder: fs.mkdtempSync(path.join(tmp, 'd-')), n: 0 }, p = me.page = await (await chrome.newContext({ viewport: { width: 390, height: 800 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true })).newPage()
  p.on('pageerror', e => wrong.push(e.message)); p.on('console', m => { if (m.type() === 'error') wrong.push(m.text()) }); p.on('request', r => { if (!r.url().startsWith('data:') && r.url() !== 'about:blank') wrong.push('asked for ' + r.url()) })
  const tell = o => p.evaluate(o => window.on(o), o).catch(() => {})
  let e
  const start = () => { e = spawn(engine[0], engine.slice(1), { env: { PATH: process.env.PATH, FILEHOLE_TRACKERS: T + ',' + T, FILEHOLE_NO_ROUTER: '1' }, stdio: ['pipe', 'pipe', 'inherit'] }); all.push(e)
    const mine = e, given = new Set(); me.say = o => mine.stdin.write(JSON.stringify(o) + '\n'); me.say({ c: 'here', list: Object.values(os.networkInterfaces()).flat().map(a => a.address.split('%')[0]) })
    readline.createInterface({ input: e.stdout }).on('line', l => { const o = JSON.parse(l)
      if (o.e === 'find') return me.say({ c: 'found', n: o.n, list: o.name === 'localhost' ? ['127.0.0.1'] : [] })
      if (o.e === 'link') { me.links.push(o.link); return tell({ e: 'copied', name: o.name }) }
      if (o.e === 'room') for (const l of o.loads) if (l.in && l.state === 'Done' && !given.has(l.id)) { given.add(l.id); setTimeout(() => tell({ e: 'saved', id: l.id, ok: true, why: '' }), 400) }
      tell(o) }); e.on('exit', () => { if (e === mine) { e = null; tell({ e: 'ended' }) } }) }
  await p.exposeFunction('toApp', l => { const o = JSON.parse(l)
    if (o.c === 'fresh') { const old = e; e = null; old?.stdin.end(); return } if (o.c === 'ready') return
    if (o.c === 'files') { tell({ e: 'copying', done: 1000 }); me.n++; setTimeout(() => tell({ e: 'ready', id: me.n, name: path.basename(me.sends), size: fs.statSync(me.sends).size, count: 1 }), 100); return }
    if (!e) start()
    if (o.c === 'send') { assert.equal(o.ready, me.n); o.paths = [me.sends] } if (o.c === 'accept') o.folder = me.folder
    me.say(o) })
  await p.addInitScript(() => { window.phone = { go: l => window.toApp(l) } })
  await p.setContent('<p>'); await p.evaluate(() => { window.phone = { go: l => window.toApp(l) } }); await p.setContent(html)
  me.tap = async s => { await p.getByRole('button', { name: s, exact: true }).first().tap() }
  me.sees = (s, ms = 60000) => p.getByText(s).first().waitFor({ timeout: ms })
  me.shot = async (n, full) => { if (process.env.SHOTS) await p.screenshot({ path: path.join(process.env.SHOTS, `phone-${n}.png`), fullPage: !!full }) }
  return me
}
try {
  const a = await phone(), b = await phone()
  await a.sees('Open a hole'); await a.shot('start')
  await b.tap('Join'); await b.sees('That isn’t a room link'); ok('a wrong link is refused in words')
  await a.tap('Open a hole'); await a.page.waitForFunction(() => [...document.querySelectorAll('input')].every(i => i.value.length > 2)); await a.shot('names')
  await a.tap('+ Add someone'); await a.page.waitForFunction(() => document.querySelectorAll('input').length === 3 && [...document.querySelectorAll('input')].every(i => i.value.length > 2))
  const names = ['Comrade Cabbage-Soup', 'Comrade Turnip', 'Comrade Sausage'], inputs = a.page.locator('input'); for (let i = 0; i < 3; i++) await inputs.nth(i).fill(names[i])
  await a.page.getByRole('button', { name: 'Remove', exact: true }).first().tap(); assert.deepEqual(await inputs.evaluateAll(l => l.map(i => i.value)), ['Comrade Cabbage-Soup', 'Comrade Sausage']); ok('names: made up, changed, taken out')
  await a.tap('Open the hole'); await a.sees('The portal is open'); await a.shot('alone'); ok('opened a room')
  await a.tap('Copy link'); while (!a.links.length) await sleep(50)
  await b.page.locator('#link').fill(`come in: ${a.links[0]}.`); await b.tap('Join'); await b.sees('You’re at the door'); await b.shot('door'); const code = await b.page.locator('.code').textContent()
  await a.sees('Comrade Sausage is at the door'); await a.shot('knock'); await a.tap(code); await b.sees('Send files'); await b.sees('2 here'); ok('in through the door with ' + code)
  a.sends = path.join(tmp, 'walrus tapes.zip'); fs.writeFileSync(a.sends, Buffer.alloc(30e6, 3)); await a.tap('Send files'); await a.sees(/^Send walrus/); await a.page.locator('#note').fill('the <u>second</u> one is better'); await a.shot('send'); await a.page.locator('#sheet').getByRole('button', { name: 'Send', exact: true }).tap()
  await b.sees('walrus tapes.zip'); await b.shot('offer'); await b.sees('“the <u>second</u> one is better”'); assert.equal(await b.page.locator('u').count(), 0); ok('someone else’s HTML stays text')
  await b.tap('Save it'); await b.sees(/^Getting walrus/).catch(() => {}); await b.page.evaluate(() => { document.getElementById('say').textContent = '' }); await b.shot('moving'); await b.sees('In Downloads, every piece checked'); await a.sees('They have it'); await b.shot('done', true); assert.equal(fs.statSync(path.join(b.folder, path.basename(a.sends))).size, 30e6); ok('30 MB went across')
  await b.page.locator('#words').fill('got it'); await b.page.locator('#words').press('Enter'); await a.sees('got it'); ok('chat')
  await b.tap('Ask for a file'); await b.sees('What would you like?', 100).catch(() => {}); await b.page.locator('#want').fill('the lake one'); await b.tap('Ask'); await a.sees('Comrade Sausage is asking you for a file'); await a.sees('“the lake one”'); await a.tap('No'); await b.sees('Comrade Cabbage-Soup said no.'); await a.tap('Off'); await a.sees('5 MB/s'); ok('asking for a file, and the speed limit')
  assert.equal(await a.page.evaluate(() => window.back()), true); await a.sees('Close the hole for everyone?'); await a.shot('leave'); await a.tap('Close it'); await b.sees('The hole is closed'); await a.sees('The hole is closed'); await b.shot('over'); ok('ended for both')
  await a.tap('Start again'); await a.sees('Join with a link'); assert.equal(await a.page.evaluate(() => window.back()), false); ok('back at the start, and the back button leaves')
  for (const p of [a, b]) assert(await p.page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)); assert.deepEqual(wrong, []); ok('no errors, and the page asked for nothing')
  console.log('all fine')
} catch (e) { console.log(wrong); throw e } finally { await chrome.close(); for (const p of all) p.kill(); fs.rmSync(tmp, { recursive: true, force: true }) }
process.exit()
