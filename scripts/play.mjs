// Plays a clip or a preset with the player app on the camera while watching the camera's stream,
// as a quick check from the PC:
//   node scripts/play.mjs <clip> [--loop] [--x=0.6 --y=0.6 --width=0.37 --height=0.37] [--opacity=1]
//                         [--seconds=15] [--snapshot=file.jpg]
//   node scripts/play.mjs --preset=<name>
// Without --loop it waits for the end of the clip; with it, it stops after --seconds.
import { execFileSync } from 'node:child_process'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { pull } from './rtsp.mjs'

const root = join(dirname(fileURLToPath(import.meta.url)), '..')
const env = {}
for (const line of readFileSync(join(root, 'camera.env'), 'utf8').split(/\r?\n/)) {
  const m = /^\s*([A-Za-z_]+)\s*[:=]\s*(.*)$/.exec(line)
  if (m) env[m[1].toLowerCase()] = m[2].trim()
}
const args = process.argv.slice(2)
const option = (name, fallback) => {
  const arg = args.find((a) => a === `--${name}` || a.startsWith(`--${name}=`))
  return arg === undefined ? fallback : arg.includes('=') ? arg.slice(arg.indexOf('=') + 1) : true
}
const clip = args.find((a) => !a.startsWith('--'))
const preset = option('preset')
if (!clip && !preset) {
  console.error('Usage: node scripts/play.mjs <clip> [--loop] [--x= --y= --width= --height=] [--opacity=] | --preset=<name>')
  process.exit(2)
}
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms))
const curl = (extra, url) => execFileSync('curl', ['-sS', '-k', '-m', '30', '--anyauth', '-u', `${env.username}:${env.password}`, ...extra, url], { maxBuffer: 1 << 26 })
// A changing query: AXIS OS blocks a client that repeats one address too often.
let n = Date.now()
const api = (path, method = 'GET') => JSON.parse(curl(['-X', method], `https://${env.ip}/local/videooverlay/api/${path}${path.includes('?') ? '&' : '?'}n=${n++}`).toString())

// A clip is only drawn while somebody watches a stream.
const stream = option('no-viewer', false) ? { ready: Promise.resolve(), stop: async () => ({}) } : pull({ host: env.ip, path: '/axis-media/media.amp?videocodec=h264&resolution=1920x1080&fps=25', username: env.username, password: env.password, nominalFps: 25 })
await stream.ready.catch((e) => console.log(`Stream: ${e.message}`))
await sleep(2000)
const query = new URLSearchParams({ file: clip ?? '' })
for (const name of ['x', 'y', 'width', 'height', 'opacity']) if (option(name) !== undefined) query.set(name, option(name))
if (option('loop', false)) query.set('loop', '1')
let answer = preset ? api(`trigger/${encodeURIComponent(preset)}`, 'POST') : api(`play?${query}`, 'POST')
if (answer.error) {
  console.error(answer.error)
  await stream.stop()
  process.exit(1)
}
const limit = Date.now() + Number(option('seconds', 15)) * 1000 + (option('loop', false) ? 0 : 60000)
let snapped = !option('snapshot')
let peak = 0
const loads = []
for (;;) {
  await sleep(1000)
  answer = api('status')
  const s = answer.session
  peak = Math.max(peak, s.cpu)
  if (s.phase === 'playing' && s.cpu > 0) loads.push(s.cpu)
  if (!snapped && s.phase === 'playing') {
    execFileSync('curl', ['-sS', '-k', '-m', '30', '--anyauth', '-u', `${env.username}:${env.password}`, '-o', String(option('snapshot')), `https://${env.ip}/axis-cgi/jpg/image.cgi?resolution=1920x1080&n=${n++}`])
    snapped = true
  }
  if (s.phase !== 'starting' && s.phase !== 'playing') break
  if (Date.now() > limit) {
    answer = api('stop', 'POST')
    break
  }
}
await sleep(1500)
const video = await stream.stop()
const s = answer.session
console.log(`${s.play.file}: ${s.phase}${s.error ? ' (' + s.error + ')' : ''}, ${s.shown} pictures shown, ${s.dropped} not shown, app ${loads.length ? (loads.reduce((a, b) => a + b, 0) / loads.length).toFixed(1) : '?'} % of the camera's CPU on average, ${peak} % at most`)
console.log(`stream: ${video.fps} fps (lowest second ${video.minFps}), longest gap ${video.maxGapMs} ms`)
process.exit(s.phase === 'error' ? 1 : 0)
