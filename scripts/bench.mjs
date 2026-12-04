// The host script of the PoC: starts a mode of the benchmark app on the camera, pulls the camera's
// RTSP stream during the run, collects the log and writes one result row per mode.
//
//   node scripts/bench.mjs <mode>[,<mode>...] [--seconds=60] [--fps=25] [--stream-fps=25]
//                          [--alpha=1] [--width=1920] [--height=1080] [--buffers=3] [--compressed]
//                          [--no-stream] [--note=text] [--file=clip.ts --threads=2 --loop]   (e5-video; without --loop the run ends with the clip)
//
// Modes: idle, e1-cpu, e1-gpu, e2-rgba, e2-yuv ("all" runs these), and e5-video, which plays a file
// uploaded with scripts/upload.mjs. The camera and its admin
// account come from camera.env. Results: results/<run>-<mode>.json (everything) and one row in
// results/results.csv. Install the app first with .\deploy.ps1.
//
// Few requests on purpose: AXIS OS blocks a client for minutes after about 5 requests to the same
// URL in 30 seconds (System.PreventDoSAttack), so every call carries a changing query.
import { execFileSync } from 'node:child_process'
import { appendFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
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
  const found = args.find((a) => a === `--${name}` || a.startsWith(`--${name}=`))
  if (!found) return fallback
  return found.includes('=') ? found.slice(found.indexOf('=') + 1) : true
}
const ALL = ['idle', 'e1-gpu', 'e1-cpu', 'e2-rgba', 'e2-yuv']
const asked = args.find((a) => !a.startsWith('--')) ?? ''
const modes = asked === 'all' ? ALL : asked.split(',').filter(Boolean)
if (!modes.length || modes.some((m) => !ALL.includes(m) && m !== 'e5-video')) {
  console.error(`Usage: node scripts/bench.mjs <mode>[,<mode>...] [--seconds=60]\nModes: ${ALL.join(', ')}, all`)
  process.exit(2)
}
const seconds = Number(option('seconds', 60))
const streamFps = Number(option('stream-fps', 25))
const withStream = !option('no-stream', false)

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms))
let counter = 0
/** A call to the camera's web server with the admin login (curl does the digest login). */
function camera(path, method = 'GET') {
  const url = `https://${env.ip}${path}${path.includes('?') ? '&' : '?'}n=${Date.now()}${counter++}`
  const out = execFileSync('curl', ['-sS', '-k', '-m', '30', '--anyauth', '-u', `${env.username}:${env.password}`, '-X', method, url], { encoding: 'utf8' })
  return out
}
const api = (path, method) => JSON.parse(camera(`/local/overlaybench/api/${path}`, method))
const params = (group) => Object.fromEntries(camera(`/axis-cgi/param.cgi?action=list&group=${group}`).split(/\r?\n/).filter((l) => l.includes('=')).map((l) => { const at = l.indexOf('='); return [l.slice(0, at).replace(/^root\./, ''), l.slice(at + 1)] }))

const device = { ...params('Brand.ProdNbr'), ...params('Properties.Firmware.Version'), ...params('Properties.System.Soc'), ...params('Properties.System.SerialNumber') }
const row0 = { model: device['Brand.ProdNbr'], soc: device['Properties.System.Soc'], os: device['Properties.Firmware.Version'], serial: device['Properties.System.SerialNumber'] }
console.log(`${row0.model}, ${row0.soc}, AXIS OS ${row0.os}`)
const info = api('info')
if (!info.overlay) console.log(`Note: the overlay library is not available: ${info.overlayError}`)

mkdirSync(join(root, 'results'), { recursive: true })
const csv = join(root, 'results', 'results.csv')
const columns = ['date', 'model', 'soc', 'os', 'mode', 'size', 'fps', 'seconds', 'shown', 'dropped', 'overBudget', 'overlayFps', 'getMs', 'decodeMs', 'uploadMs', 'drawMs', 'submitMs', 'workMsAvg', 'workMsMax', 'cpuProcess', 'cpuSystem', 'memoryMb', 'temperatureMax', 'streamFps', 'streamMinFps', 'streamKbit', 'streamGaps', 'streamMaxGapMs', 'error', 'file', 'threads', 'note']
if (!existsSync(csv)) writeFileSync(csv, columns.join(',') + '\n')
const round = (v, digits = 2) => (typeof v === 'number' && Number.isFinite(v) ? Number(v.toFixed(digits)) : '')

for (const mode of modes) {
  const query = new URLSearchParams({ mode, seconds: String(seconds) })
  for (const name of ['fps', 'alpha', 'width', 'height', 'buffers', 'file', 'threads']) if (option(name) !== undefined) query.set(name, String(option(name)))
  if (option('compressed', false)) query.set('compressed', '1')
  if (option('loop', false)) query.set('loop', '1')
  console.log(`\n== ${mode}, ${seconds} s`)
  // The stream is pulled from a few seconds before the run to a few after, as a viewer would.
  const path = `/axis-media/media.amp?videocodec=h264&resolution=1920x1080${streamFps ? `&fps=${streamFps}` : ''}`
  const stream = withStream ? pull({ host: env.ip, path, username: env.username, password: env.password, nominalFps: streamFps || 25 }) : null
  if (stream) {
    await stream.ready.catch((e) => console.log(`Stream: ${e.message}`))
    await sleep(3000)
  }
  let started
  try {
    started = api(`run?${query}`, 'POST')
  } catch (e) {
    console.error(`Could not start: ${e.message}`)
    stream?.stop()
    process.exit(1)
  }
  if (started.error) {
    console.error(`Could not start: ${started.error}`)
    stream?.stop()
    process.exit(1)
  }
  // A video that is played once ends its run itself, so the run is asked about now and then.
  let status = { run: { running: true } }
  for (const end = Date.now() + seconds * 1000 + 20000; status.run?.running && Date.now() < end; ) {
    await sleep(mode === 'e5-video' ? 2500 : Math.min(seconds * 1000 + 1500, Math.max(2500, end - 18500 - Date.now())))
    status = api('status')
  }
  const samples = api('samples?from=0').samples
  const video = stream ? stream.stop() : null
  const run = status.run
  const date = new Date(run.started * 1000).toISOString()
  const name = `${date.replace(/[:.]/g, '-').slice(0, 19)}-${mode}`
  writeFileSync(join(root, 'results', `${name}.json`), JSON.stringify({ device: row0, run, stream: video, samples }, null, 1))
  const row = {
    date, ...row0, mode, size: `${run.config.width}x${run.config.height}`, fps: run.config.fps, seconds: round(run.elapsed, 1),
    shown: run.shown, dropped: run.dropped, overBudget: run.overBudget, overlayFps: round(run.fps),
    getMs: round(run.getMs.avg), decodeMs: round(run.decodeMs.avg), uploadMs: round(run.uploadMs.avg), drawMs: round(run.drawMs.avg), submitMs: round(run.submitMs.avg),
    workMsAvg: round(run.workMs.avg), workMsMax: round(run.workMs.max), cpuProcess: round(run.cpuProcess.avg, 1), cpuSystem: round(run.cpuSystem.avg, 1),
    memoryMb: round(run.memoryMb.max, 1), temperatureMax: run.temperature ? round(run.temperature.max, 1) : '',
    streamFps: video ? round(video.fps) : '', streamMinFps: video ? video.minFps : '', streamKbit: video ? round(video.kbit, 0) : '',
    streamGaps: video ? video.gaps : '', streamMaxGapMs: video ? round(video.maxGapMs, 1) : '',
    error: run.error ?? video?.error ?? '', file: run.config.file, threads: mode === 'e5-video' ? run.config.threads : '', note: option('note', ''),
  }
  appendFileSync(csv, columns.map((c) => { const v = String(row[c] ?? ''); return /[",\n]/.test(v) ? `"${v.replace(/"/g, '""')}"` : v }).join(',') + '\n')
  console.log(`overlay: ${row.shown} frames, ${row.dropped} dropped, ${row.overBudget} over budget, ${row.overlayFps} fps; work ${row.workMsAvg} ms avg, ${row.workMsMax} ms max (${mode === 'e5-video' ? `decode ${row.decodeMs} on its own threads, ` : ''}get ${row.getMs}, upload ${row.uploadMs}, draw ${row.drawMs}, submit ${row.submitMs})`)
  console.log(`load: app ${row.cpuProcess} % of a core, device ${row.cpuSystem} % of ${info.cores} cores, ${row.memoryMb} MB, ${row.temperatureMax} C`)
  if (video) console.log(`stream: ${row.streamFps} fps (lowest second ${row.streamMinFps}), ${row.streamKbit} kbit/s, ${row.streamGaps} late frames, longest gap ${row.streamMaxGapMs} ms${video.error ? `, ${video.error}` : ''}`)
  if (run.error) console.log(`ERROR: ${run.error}`)
  await sleep(2000)
}
console.log(`\nRows added to ${csv}`)
