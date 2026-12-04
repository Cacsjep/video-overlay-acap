// End-to-end test of the player app (Video Overlay) from outside, through the camera's web server:
// every address of the API, with good and bad requests, while a viewer pulls the camera's stream.
//   node scripts/e2e.mjs
// Needs the test files of clips/t (see README). Takes about a minute. Leaves no clip or preset of
// its own on the camera.
import { execFileSync } from 'node:child_process'
import { mkdtempSync, readFileSync, statSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { pull } from './rtsp.mjs'

const root = join(dirname(fileURLToPath(import.meta.url)), '..')
const env = {}
for (const line of readFileSync(join(root, 'camera.env'), 'utf8').split(/\r?\n/)) {
  const m = /^\s*([A-Za-z_]+)\s*[:=]\s*(.*)$/.exec(line)
  if (m) env[m[1].toLowerCase()] = m[2].trim()
}
const base = `https://${env.ip}/local/videooverlay/`
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms))
const temporary = mkdtempSync(join(tmpdir(), 'e2e-'))
let n = Date.now()
// One request: { status, body (parsed when JSON), text }. A changing query, because AXIS OS blocks
// a client that repeats one address too often.
function request(method, path, { file, headers = [], login = true, seconds = 60 } = {}) {
  const url = base + path + (path.includes('?') ? '&' : '?') + 'n=' + n++
  const args = ['-sS', '-k', '--compressed', '-m', String(seconds), '-X', method, '-w', '\n%{http_code}', '-H', 'Expect:']
  if (login) args.push('--anyauth', '-u', `${env.username}:${env.password}`)
  for (const header of headers) args.push('-H', header)
  if (file) args.push('-H', 'Content-Type: application/octet-stream', '--data-binary', '@' + file)
  let out
  try { out = execFileSync('curl', [...args, url], { encoding: 'utf8', maxBuffer: 1 << 26, stdio: ['ignore', 'pipe', 'ignore'] }) } catch (e) { out = String(e.stdout || '') + '\n0' }
  const cut = out.lastIndexOf('\n')
  const text = out.slice(0, cut)
  let body = null
  try { body = JSON.parse(text) } catch (e) { /* not JSON */ }
  return { status: Number(out.slice(cut + 1)), body, text }
}
function upload(local, name, piece = 4 * 1024 * 1024) {
  const data = readFileSync(local)
  let last
  for (let offset = 0; offset < data.length; offset += piece) {
    const part = join(temporary, 'piece')
    writeFileSync(part, data.subarray(offset, offset + piece))
    last = request('PUT', `api/media/${name}?offset=${offset}`, { file: part })
    if (last.status !== 200) return last
  }
  return last
}
let failed = 0, passed = 0
function check(what, ok, detail = '') {
  if (ok) passed++
  else failed++
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${what}${ok || !detail ? '' : '  -> ' + detail}`)
}
const show = (r) => `${r.status} ${r.text.slice(0, 200)}`
const session = () => request('GET', 'api/status').body?.session
async function until(phases, seconds) {
  let s
  for (const end = Date.now() + seconds * 1000; Date.now() < end; ) {
    s = session()
    if (s && phases.includes(s.phase)) return s
    await sleep(700)
  }
  return s
}
const T = (name) => join(root, 'clips', 't', name)
const clipOf = (list, name) => list.body?.clips?.find((c) => c.name === name)

// A clip is only drawn while somebody watches a stream.
const stream = pull({ host: env.ip, path: '/axis-media/media.amp?videocodec=h264&resolution=1920x1080&fps=25', username: env.username, password: env.password, nominalFps: 25 })
await stream.ready.catch((e) => console.log(`Stream: ${e.message}`))

let r
console.log('-- access')
r = request('GET', 'api/info', { login: false })
check('no login is refused by the camera', r.status === 401, show(r))
r = request('GET', 'api/info')
check('info', r.status === 200 && r.body?.app === 'videooverlay' && r.body.overlay === true, show(r))
r = request('POST', 'api/stop', { headers: ['Origin: https://elsewhere.example'] })
check('a request from a foreign page is refused', r.status === 403, show(r))
r = request('GET', 'api/nothing')
check('unknown address', r.status === 404 && !!r.body?.error, show(r))
r = request('GET', 'ui/')
check('the page', r.status === 200 && r.text.includes('<title>Video Overlay</title>'), show(r))
r = request('GET', 'ui/../../etc/passwd')
check('no file outside the page', r.status === 404 || r.status === 400, show(r))

r = request('GET', 'api/streams')
check('the camera resolution and its streams', r.status === 200 && r.body?.picture?.width > 0 && r.body.picture.height > 0 && r.body.streams?.some((x) => x.width === 1920 && x.height === 1080 && x.channel === 1), show(r))
check('info names the camera resolution', request('GET', 'api/info').body?.picture?.width === r.body?.picture?.width)

console.log('-- clips')
for (const name of ['e2e-short.ts', 'e2e-second.ts', 'e2e-4k.ts', 'e2e-60.ts', 'e2e-422.ts', 'e2e-garbage.ts', 'e2e-pieces.ts']) request('DELETE', `api/media/${name}`)
r = upload(T('short.ts'), 'e2e-short.ts')
check('upload', r.status === 200 && r.body?.size === statSync(T('short.ts')).size, show(r))
r = upload(T('short.ts'), 'e2e-pieces.ts', 100000)
check('upload in many pieces', r.status === 200 && r.body?.size === statSync(T('short.ts')).size, show(r))
r = request('PUT', 'api/media/e2e-pieces.ts?offset=5', { file: T('garbage.ts') })
check('a piece at the wrong place is refused', r.status === 409, show(r))
r = request('PUT', 'api/media/..%2Fevil?offset=0', { file: T('garbage.ts') })
check('a name with a path is refused', r.status === 404 || r.status === 400, show(r))
r = request('PUT', 'api/media/.hidden?offset=0', { file: T('garbage.ts') })
check('a hidden name is refused', r.status === 404, show(r))
writeFileSync(join(temporary, 'large'), Buffer.alloc(5 * 1024 * 1024))
r = request('PUT', 'api/media/e2e-large.ts?offset=0', { file: join(temporary, 'large') })
check('a piece over 4 MB is refused with a reason', r.status === 413 && !!r.body?.error, show(r))
upload(T('short.ts'), 'e2e-second.ts'); upload(T('big4k.ts'), 'e2e-4k.ts'); upload(T('fast60.ts'), 'e2e-60.ts'); upload(T('chroma422.ts'), 'e2e-422.ts'); upload(T('garbage.ts'), 'e2e-garbage.ts')
r = request('GET', 'api/media')
let c = clipOf(r, 'e2e-short.ts')
check('the list describes a clip', c?.video?.codec === 'mpeg2video' && c.video.width === 960 && c.video.height === 540 && c.video.fps === 25 && Math.abs(c.video.seconds - 3) < 0.3 && c.problem === null, JSON.stringify(c))
c = clipOf(r, 'e2e-pieces.ts')
check('the clip sent in many pieces is whole', c?.size === statSync(T('short.ts')).size && c.problem === null, JSON.stringify(c))
check('4K is listed as not playable', !!clipOf(r, 'e2e-4k.ts')?.problem, JSON.stringify(clipOf(r, 'e2e-4k.ts')))
check('60 pictures a second is listed as not playable', !!clipOf(r, 'e2e-60.ts')?.problem, JSON.stringify(clipOf(r, 'e2e-60.ts')))
check('4:2:2 is listed as not playable', !!clipOf(r, 'e2e-422.ts')?.problem, JSON.stringify(clipOf(r, 'e2e-422.ts')))
check('a file that is no video is listed as not playable', !!clipOf(r, 'e2e-garbage.ts')?.problem, JSON.stringify(clipOf(r, 'e2e-garbage.ts')))
check('the list adds up the storage', r.body?.used >= statSync(T('short.ts')).size * 3 && r.body.limit > r.body.used, `${r.body?.used} of ${r.body?.limit}`)

console.log('-- play')
for (const [what, query] of [['no file', ''], ['a file that is not there', 'file=e2e-none.ts'], ['a path as file', 'file=../presets.txt'], ['x out of range', 'file=e2e-short.ts&x=1.5'], ['a rectangle outside the picture', 'file=e2e-short.ts&x=0.8&width=0.5'], ['a tiny rectangle', 'file=e2e-short.ts&width=0.01&height=0.01'], ['text as a number', 'file=e2e-short.ts&opacity=half']]) {
  r = request('POST', 'api/play?' + query)
  check(`play with ${what} is refused`, r.status === 400 && !!r.body?.error, show(r))
}
r = request('GET', 'api/play?file=e2e-short.ts')
check('play needs POST', r.status === 404, show(r))
for (const name of ['e2e-4k.ts', 'e2e-60.ts', 'e2e-422.ts', 'e2e-garbage.ts']) {
  request('POST', 'api/play?file=' + name)
  const s = await until(['error', 'ended', 'stopped'], 8)
  check(`playing ${name} ends in an error with a reason`, s?.phase === 'error' && !!s.error, JSON.stringify(s))
}
r = request('POST', 'api/play?file=e2e-short.ts&x=0.5&y=0.5&width=0.4&height=0.4&opacity=0.8')
check('play once', r.status === 200 && r.body?.session?.play?.file === 'e2e-short.ts' && r.body.session.play.loop === false, show(r))
let s = await until(['playing'], 6)
check('it is playing, with what the video holds', s?.phase === 'playing' && s.video?.width === 960, JSON.stringify(s))
check('it names the streams it is drawn into', s?.streams?.some((x) => x.width === 1920 && x.height === 1080), JSON.stringify(s?.streams))
r = request('PUT', 'api/media/e2e-short.ts?offset=0', { file: T('garbage.ts') })
check('the clip that plays cannot be overwritten', r.status === 409, show(r))
r = request('GET', 'api/events', { seconds: 3 })
const events = r.text.split('\n').filter((l) => l.startsWith('data: ')).map((l) => JSON.parse(l.slice(6)))
check('the live stream of the status', events.length >= 3 && events.every((e) => 'session' in e), `${events.length} events`)
s = await until(['ended', 'error', 'stopped'], 10)
check('it ends by itself with every picture shown', s?.phase === 'ended' && s.shown === 75 && s.dropped === 0, JSON.stringify(s))
r = request('POST', 'api/play?file=e2e-short.ts&loop=1')
check('play looped, whole picture', r.status === 200 && r.body?.session?.play?.loop === true && r.body.session.play.width === 1, show(r))
await sleep(5000)
s = session()
check('it plays on past the end of the clip', s?.phase === 'playing' && s.shown > 85, JSON.stringify(s))
check('it reports its load', s?.fps > 20 && s.cpu > 0 && s.cpu < 30 && s.memoryMb > 0, JSON.stringify(s))
const first = s?.id
r = request('POST', 'api/play?file=e2e-second.ts&loop=1&x=0&y=0&width=0.3&height=0.3')
s = await until(['playing'], 6)
check('a second play replaces the first', r.status === 200 && s?.play?.file === 'e2e-second.ts' && s.id !== first, JSON.stringify(s))
r = request('POST', 'api/stop')
check('stop', r.status === 200 && r.body?.session?.phase === 'stopped', show(r))
r = request('POST', 'api/stop')
check('stop again changes nothing', r.status === 200 && r.body?.session?.phase === 'stopped', show(r))
request('POST', 'api/play?file=e2e-second.ts&loop=1')
await until(['playing'], 6)
r = request('DELETE', 'api/media/e2e-second.ts')
s = session()
check('deleting the clip that plays stops it', r.status === 200 && s?.phase === 'stopped' && !clipOf(request('GET', 'api/media'), 'e2e-second.ts'), JSON.stringify(s))

console.log('-- presets')
for (const name of ['e2e-preset', 'e2e-other']) request('DELETE', `api/presets/${name}`)
r = request('PUT', 'api/presets/e2e-preset?file=e2e-short.ts&x=0.1&y=0.2&width=0.5&height=0.5&opacity=0.9&loop=1')
check('save a preset', r.status === 200, show(r))
r = request('GET', 'api/presets')
let p = r.body?.find?.((x) => x.name === 'e2e-preset')
check('the preset is listed as saved', p?.play?.file === 'e2e-short.ts' && p.play.x === 0.1 && p.play.y === 0.2 && p.play.width === 0.5 && p.play.opacity === 0.9 && p.play.loop === true, JSON.stringify(p))
r = request('PUT', 'api/presets/e2e-preset?file=e2e-short.ts')
p = request('GET', 'api/presets').body?.filter?.((x) => x.name === 'e2e-preset')
check('saving again replaces it', r.status === 200 && p?.length === 1 && p[0].play.loop === false && p[0].play.width === 1, JSON.stringify(p))
r = request('PUT', 'api/presets/e2e-other?file=e2e-none.ts')
check('a preset for a clip that is not there is refused', r.status === 400, show(r))
r = request('PUT', 'api/presets/bad%20name?file=e2e-short.ts')
check('a preset name with a space is refused', r.status === 404, show(r))
r = request('POST', 'api/trigger/e2e-preset')
check('trigger', r.status === 200 && r.body?.session?.play?.file === 'e2e-short.ts', show(r))
r = request('GET', 'api/trigger/e2e-preset')
check('trigger needs POST', r.status === 404, show(r))
r = request('POST', 'api/trigger/e2e-none')
check('trigger of an unknown preset', r.status === 404, show(r))
s = await until(['ended', 'error', 'stopped'], 10)
check('the triggered clip plays to its end', s?.phase === 'ended' && s.shown === 75, JSON.stringify(s))
request('DELETE', 'api/media/e2e-short.ts')
p = request('GET', 'api/presets').body?.find?.((x) => x.name === 'e2e-preset')
check('a preset whose clip is gone says so', p && p.play === null && !!p.problem, JSON.stringify(p))
r = request('POST', 'api/trigger/e2e-preset')
check('and cannot be triggered', r.status === 409, show(r))
r = request('DELETE', 'api/presets/e2e-preset')
check('delete the preset', r.status === 200 && !request('GET', 'api/presets').body?.some?.((x) => x.name === 'e2e-preset'), show(r))

for (const name of ['e2e-short.ts', 'e2e-second.ts', 'e2e-4k.ts', 'e2e-60.ts', 'e2e-422.ts', 'e2e-garbage.ts', 'e2e-pieces.ts', 'e2e-large.ts']) request('DELETE', `api/media/${name}`)
check('nothing of the test is left', !request('GET', 'api/media').body?.clips?.some((x) => x.name.startsWith('e2e-')))
const video = await stream.stop()
check("the camera's stream kept its rate", video.fps > 24.5, `${video.fps} fps, lowest second ${video.minFps}`)
console.log(`\n${passed} passed, ${failed} failed`)
process.exit(failed ? 1 : 0)
