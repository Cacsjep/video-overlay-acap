// The page of Overlay Bench: choose an experiment, run it, watch the camera's picture and one line
// of measurements per second. Plain JavaScript, no framework. The app's API is at ../api/.
import './style.css'

const API = '../api/'
const $ = (id) => document.getElementById(id)
const esc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c])
const fmt = (v, digits = 1) => (typeof v === 'number' && Number.isFinite(v) ? v.toFixed(digits) : '–')

const MODES = [
  { id: 'e1-gpu', tag: 'E1', title: 'Full picture, GPU', sub: 'An animated full overlay drawn by the GPU straight into the overlay buffer' },
  { id: 'e1-cpu', tag: 'E1', title: 'Full picture, CPU', sub: 'The same picture written by the CPU into the overlay buffer' },
  { id: 'e2-rgba', tag: 'E2', title: 'New texture per frame, RGBA', sub: 'A fresh full RGBA picture uploaded to the GPU every frame' },
  { id: 'e2-yuv', tag: 'E2', title: 'New texture per frame, YUV', sub: 'Luma and half-size chroma planes uploaded every frame, converted in a shader' },
  { id: 'idle', tag: '0', title: 'No overlay', sub: 'Only measures the load of the camera, as the line to compare with' },
]
const SETTINGS = [
  { id: 'size', title: 'Overlay size', options: [['1920x1080', '1920 × 1080'], ['1280x720', '1280 × 720'], ['960x540', '960 × 540'], ['640x360', '640 × 360']] },
  { id: 'fps', title: 'Updates per second', options: [['25', '25'], ['30', '30'], ['50', '50'], ['12', '12']] },
  { id: 'seconds', title: 'Duration', options: [['10', '10 seconds'], ['60', '1 minute'], ['600', '10 minutes'], ['1800', '30 minutes'], ['86400', '24 hours']] },
  { id: 'alpha', title: 'Opacity', options: [['1', '100 %'], ['0.75', '75 %'], ['0.5', '50 %']] },
  { id: 'buffers', title: 'Overlay buffers', options: [['3', '3'], ['2', '2']] },
]

const keep = {
  get(name, fallback) { try { return localStorage.getItem('overlaybench.' + name) ?? fallback } catch (e) { return fallback } },
  set(name, value) { try { localStorage.setItem('overlaybench.' + name, value) } catch (e) { /* not kept */ } },
}
let mode = keep.get('mode', 'e1-gpu')
if (!MODES.some((m) => m.id === mode)) mode = 'e1-gpu'
const settings = Object.fromEntries(SETTINGS.map((s) => [s.id, s.options.some(([v]) => v === keep.get(s.id, '')) ? keep.get(s.id) : s.options[s.id === 'seconds' ? 1 : 0][0]]))

let run = null // the run as the app reports it
let samples = [] // its per-second lines
let busy = false // a start or stop request is on its way

// A changing query: AXIS OS blocks a client that repeats one URL too often.
const stamp = (url) => url + (url.includes('?') ? '&' : '?') + 'n=' + Date.now()
async function call(path, method = 'GET') {
  const response = await fetch(stamp(API + path), { method, cache: 'no-store', credentials: 'same-origin' })
  const body = await response.json().catch(() => ({}))
  if (!response.ok) throw new Error(body.error || 'The app answered ' + response.status)
  return body
}

// ---- Experiments and settings ----

function drawModes() {
  const on = !!(run && run.running)
  $('modes').innerHTML = MODES.map((m) =>
    `<button class="row" role="radio" aria-checked="${m.id === mode}" data-mode="${m.id}"${on ? ' disabled' : ''}>` +
    `<span class="tag">${m.tag}</span><span class="grow"><span class="title">${esc(m.title)}</span><span class="sub">${esc(m.sub)}</span></span></button>`).join('')
}
$('modes').onclick = (event) => {
  const row = event.target.closest('[data-mode]')
  if (!row || row.disabled) return
  mode = row.dataset.mode
  keep.set('mode', mode)
  drawModes()
  drawRun()
}

function drawSettings() {
  const on = !!(run && run.running)
  $('settings').innerHTML = SETTINGS.map((s) =>
    `<label class="row"><span class="grow"><span class="title">${esc(s.title)}</span></span><select data-setting="${s.id}"${on || (mode === 'idle' && s.id !== 'seconds') ? ' disabled' : ''}>` +
    s.options.map(([value, label]) => `<option value="${value}"${settings[s.id] === value ? ' selected' : ''}>${esc(label)}</option>`).join('') + '</select></label>').join('')
}
$('settings').onchange = (event) => {
  const select = event.target.closest('[data-setting]')
  if (!select) return
  settings[select.dataset.setting] = select.value
  keep.set(select.dataset.setting, select.value)
}

// ---- Run and Stop ----

const ICON = {
  play: '<svg width="20" height="20" viewBox="0 0 24 24"><path fill="currentColor" d="M8,5.14V19.14L19,12.14L8,5.14Z"/></svg>',
  stop: '<svg width="20" height="20" viewBox="0 0 24 24"><path fill="currentColor" d="M18,18H6V6H18V18Z"/></svg>',
}
function drawRun() {
  const on = !!(run && run.running)
  const button = $('runBtn')
  button.innerHTML = on ? ICON.stop + 'Stop' : ICON.play + 'Run'
  button.classList.toggle('danger', on)
  button.classList.toggle('primary', !on)
  button.disabled = busy
  const badge = $('runBadge')
  badge.classList.toggle('on', on)
  if (on) {
    const m = MODES.find((x) => x.id === run.config.mode)
    badge.textContent = `${m ? m.title : run.config.mode} · ${clock(run.elapsed)} of ${clock(run.config.seconds)}`
  } else {
    badge.textContent = 'Idle'
  }
}
const clock = (seconds) => {
  const s = Math.max(0, Math.round(seconds))
  return s >= 3600 ? `${Math.floor(s / 3600)}:${String(Math.floor((s % 3600) / 60)).padStart(2, '0')}:${String(s % 60).padStart(2, '0')}` : `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`
}
$('runBtn').onclick = async () => {
  if (busy) return
  busy = true
  drawRun()
  try {
    if (run && run.running) {
      await call('stop', 'POST')
    } else {
      const [width, height] = settings.size.split('x')
      const query = new URLSearchParams({ mode, width, height, fps: settings.fps, seconds: settings.seconds, alpha: settings.alpha, buffers: settings.buffers })
      samples = []
      $('lines').textContent = ''
      await call('run?' + query, 'POST')
    }
  } catch (e) {
    line('error', '', e.message)
  }
  busy = false
  drawRun()
}

// ---- Measurements ----

const HEAD = '  fps  drop   work avg/max ms    get  upload   draw  submit    app %  device %     MB     °C'
function sampleText(s) {
  const pad = (v, n) => String(v).padStart(n)
  return pad(fmt(s.fps, 1), 5) + pad(s.dropped, 6) + pad(fmt(s.workMs.avg, 1) + ' / ' + fmt(s.workMs.max, 1), 18) + pad(fmt(s.getMs.avg, 2), 7) + pad(fmt(s.uploadMs.avg, 2), 8) +
    pad(fmt(s.drawMs.avg, 2), 7) + pad(fmt(s.submitMs.avg, 2), 8) + pad(fmt(s.cpuProcess, 0), 9) + pad(fmt(s.cpuSystem, 0), 10) + pad(fmt(s.memoryMb, 0), 7) + pad(s.temperature == null ? '–' : fmt(s.temperature, 0), 7)
}
function line(kind, time, text) {
  const lines = $('lines')
  const stick = lines.scrollTop + lines.clientHeight >= lines.scrollHeight - 30
  const el = document.createElement('div')
  el.className = 'ln ' + kind
  el.innerHTML = `<span class="t">${esc(time)}</span><span class="tx">${esc(text)}</span>`
  lines.appendChild(el)
  // A day of lines is too many for a page: the oldest go.
  while (lines.childElementCount > 2000) lines.firstElementChild.remove()
  if (stick) lines.scrollTop = lines.scrollHeight
  $('outEmpty').hidden = true
}

function drawTiles() {
  const last = samples[samples.length - 1]
  const budget = run ? 1000 / run.config.fps : 40
  const idle = run && run.config.mode === 'idle'
  const tiles = !run ? [] : [
    { k: 'Overlay updates', v: idle ? '–' : fmt(last ? last.fps : run.fps, 1), unit: idle ? '' : `of ${run.config.fps} /s`, state: !idle && last && last.fps < run.config.fps - 0.6 ? 'bad' : '' },
    { k: 'Dropped frames', v: idle ? '–' : String(run.dropped), unit: idle ? '' : `of ${run.shown + run.dropped}`, state: idle ? '' : run.dropped ? 'bad' : 'good' },
    { k: 'Work per frame', v: idle ? '–' : fmt(run.workMs.avg, 1), unit: idle ? '' : `ms, max ${fmt(run.workMs.max, 1)} of ${fmt(budget, 0)}`, state: !idle && run.workMs.max > budget ? 'bad' : '' },
    { k: 'App CPU', v: fmt(last ? last.cpuProcess : run.cpuProcess.avg, 0), unit: '% of one core' },
    { k: 'Device CPU', v: fmt(last ? last.cpuSystem : run.cpuSystem.avg, 0), unit: '% of all cores' },
    { k: 'Memory, temperature', v: fmt(last ? last.memoryMb : run.memoryMb.max, 0), unit: `MB${last && last.temperature != null ? `, ${fmt(last.temperature, 0)} °C` : ''}` },
  ]
  $('tiles').innerHTML = tiles.map((t) => `<div class="tile ${t.state || ''}"><span class="k">${esc(t.k)}</span><span class="v">${esc(t.v)} <small>${esc(t.unit || '')}</small></span></div>`).join('')
}

// The work per frame of every second: average (yellow), longest (grey), and the frame time as the red line.
function drawChart() {
  const chart = $('chart')
  const shown = samples.slice(-300).filter((s) => s.shown > 0)
  if (!run || run.config.mode === 'idle' || shown.length < 2) {
    chart.innerHTML = ''
    chart.hidden = true
    return
  }
  chart.hidden = false
  const [w, h, left, top, bottom] = [chart.clientWidth || 600, chart.clientHeight || 84, 30, 6, 4]
  const budget = 1000 / run.config.fps
  const peak = Math.max(budget * 1.15, ...shown.map((s) => s.workMs.max))
  const x = (i) => left + (i / (shown.length - 1)) * (w - left - 4)
  const y = (v) => top + (1 - Math.min(v, peak) / peak) * (h - top - bottom)
  const path = (pick) => shown.map((s, i) => `${i ? 'L' : 'M'}${x(i).toFixed(1)},${y(pick(s)).toFixed(1)}`).join('')
  chart.innerHTML = `<svg viewBox="0 0 ${w} ${h}" preserveAspectRatio="none">` +
    `<line class="axis" x1="${left}" x2="${w}" y1="${y(0)}" y2="${y(0)}"/>` +
    `<line class="budget" x1="${left}" x2="${w}" y1="${y(budget)}" y2="${y(budget)}"/>` +
    `<path class="max" d="${path((s) => s.workMs.max)}"/><path class="avg" d="${path((s) => s.workMs.avg)}"/>` +
    `<text class="b" x="0" y="${y(budget) + 3}">${fmt(budget, 0)} ms</text><text x="0" y="${y(0)}">0</text>` +
    `<text class="a" x="${w - 4}" y="${Math.max(10, y(shown[shown.length - 1].workMs.avg) - 5)}" text-anchor="end">average ${fmt(shown[shown.length - 1].workMs.avg, 1)} ms</text></svg>`
}

// ---- Results ----

/** Pass or fail by the criteria the PoC plan proposes, or '' where none applies. */
function verdict(r) {
  if (r.error) return ['fail', 'Error']
  if (r.config.mode === 'idle') return ['', 'Baseline']
  if (r.dropped > 0 || r.overBudget > 0 || r.noStream > 0) return ['fail', 'Fail']
  if (r.config.mode.startsWith('e2') && r.uploadMs.avg > 5) return ['fail', 'Fail']
  return ['pass', 'Pass']
}
async function loadResults() {
  let list = []
  try { list = await call('results') } catch (e) { /* shown as empty */ }
  $('clearBtn').hidden = !list.length
  $('results').innerHTML = list.length ? list.slice(-30).reverse().map((r) => {
    const m = MODES.find((x) => x.id === r.config.mode)
    const [state, word] = verdict(r)
    const when = new Date(r.started * 1000).toLocaleString([], { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' })
    const what = r.error ? r.error : r.config.mode === 'idle'
      ? `Device CPU ${fmt(r.cpuSystem.avg, 0)} %, ${clock(r.elapsed)}`
      : `${r.shown} frames, ${r.dropped} dropped, work ${fmt(r.workMs.avg, 1)} ms (max ${fmt(r.workMs.max, 1)})${r.config.mode.startsWith('e2') ? `, upload ${fmt(r.uploadMs.avg, 1)} ms` : ''}, app CPU ${fmt(r.cpuProcess.avg, 0)} %`
    return `<div class="row"><span class="grow"><span class="title">${esc(m ? m.title : r.config.mode)}</span><span class="sub">${esc(`${r.config.width} × ${r.config.height} at ${r.config.fps}/s, ${clock(r.elapsed)} · ${when}`)}</span><span class="sub">${esc(what)}</span></span><span class="val ${state}">${word}</span></div>`
  }).join('') : '<p class="empty">No finished runs yet</p>'
}
$('clearBtn').onclick = async () => {
  try { await call('results', 'DELETE') } catch (e) { line('error', '', e.message) }
  loadResults()
}

// ---- Device: what the camera is, and the GPU capability table (E3) ----

async function loadDevice() {
  const rows = []
  const add = (k, v) => { if (v) rows.push(`<div class="row kv"><span class="title">${esc(k)}</span><span class="val">${esc(v)}</span></div>`) }
  const show = () => { $('device').innerHTML = rows.join('') || '<p class="empty">Reading…</p>' }
  show()
  try {
    const text = await (await fetch(stamp('/axis-cgi/param.cgi?action=list&group=Brand.ProdFullName,Properties.System.Soc,Properties.Firmware.Version'), { credentials: 'same-origin' })).text()
    const value = (name) => (new RegExp(name.replace(/\./g, '\\.') + '=(.*)').exec(text) || [])[1]
    add('Camera', value('Brand.ProdFullName'))
    add('Chip', value('Properties.System.Soc'))
    add('AXIS OS', value('Properties.Firmware.Version'))
    show()
  } catch (e) { /* the app's own facts follow */ }
  try {
    const caps = await call('caps')
    add('Processor', `${caps.cores} cores${caps.cpu ? ', ' + caps.cpu : ''}`)
    if (caps.gpu.available) {
      add('GPU', caps.gpu.renderer)
      add('Graphics API', caps.gpu.version)
      add('Largest texture', `${caps.gpu.maxTextureSize} × ${caps.gpu.maxTextureSize}`)
      const families = [...new Set(caps.gpu.compressedFormats.map((f) => f.split(/[_ ]/)[0]))]
      add('Compressed textures', families.join(', ') + ` (${caps.gpu.compressedFormats.length} formats)`)
    } else add('GPU', 'Not available: ' + caps.gpu.error)
    add('OpenCL', caps.opencl.available ? caps.opencl.version.trim() : 'Not available')
    if (caps.overlay.available) {
      const f = caps.overlay.formatGpuCompressed
      add('Overlay buffers', `${caps.overlay.dmaBuf ? 'dma-buf, ' : 'no dma-buf, '}${f.fourcc || f.error}${f.modifier && f.modifier !== '0x0' ? ' modifier ' + f.modifier : ''}`)
    } else add('Overlay', 'Not available: ' + caps.overlay.error)
  } catch (e) {
    add('GPU', e.message)
  }
  show()
}

// ---- The live stream of the app: once a second the run and its new lines ----

let wasRunning = false
let shownRun = 0
function onEvent(data) {
  const before = run
  run = data.run
  if (run && run.id !== shownRun) {
    // Another run than the one on the page (started here, by the host script or in another tab).
    shownRun = run.id
    samples = []
    $('lines').textContent = ''
    if (run.running || data.samples.length) line('head', 's', HEAD)
  }
  if (run) {
    for (const [i, s] of data.samples.entries()) {
      if (data.from + i < samples.length) continue
      samples.push(s)
      line(s.dropped || s.overBudget ? 'warn' : '', fmt(s.t, 0), run.config.mode === 'idle' ? sampleText(s).replace(/^.{60}/, (m) => ' '.repeat(m.length)) : sampleText(s))
    }
  }
  const running = !!(run && run.running)
  if (wasRunning && !running && run) {
    if (run.error) line('error', '', run.error)
    else line('head', '', `Ended after ${clock(run.elapsed)}: ${run.shown} frames shown, ${run.dropped} dropped, ${run.overBudget} over the frame time`)
    loadResults()
  }
  if (running !== wasRunning || (before && before.id) !== (run && run.id)) {
    wasRunning = running
    drawModes()
    drawSettings()
  }
  drawRun()
  drawTiles()
  drawChart()
}
function listen() {
  const source = new EventSource(stamp(API + 'events'))
  source.onmessage = (event) => { try { onEvent(JSON.parse(event.data)) } catch (e) { /* a broken line is skipped */ } }
  source.onerror = () => {
    // The browser would retry at once and again: AXIS OS blocks that. Retry slowly instead.
    source.close()
    setTimeout(listen, 5000)
  }
}

// ---- Live picture ----

let stopLive = null
let liveRetry = 0
let liveTimer = 0
async function startLive() {
  clearTimeout(liveTimer)
  const video = $('liveVideo')
  const state = $('liveState')
  state.hidden = false
  state.textContent = 'Connecting to the camera…'
  try {
    const { play } = await import('./live.js')
    if ($('liveBtn').getAttribute('aria-pressed') !== 'true') return
    stopLive = play(video, (event) => {
      if (event === 'playing') {
        liveRetry = 0
        state.hidden = true
        video.classList.remove('dim')
      } else if (event === 'unsupported') {
        state.hidden = false
        state.textContent = 'The stream is not H.264, so it cannot be shown here'
      } else {
        endLive()
        state.hidden = false
        state.textContent = 'The live picture stopped. Trying again…'
        // Slower each time: AXIS OS blocks a client that asks too often.
        liveRetry = Math.min(30000, (liveRetry || 2500) * 2)
        liveTimer = setTimeout(() => { if ($('liveBtn').getAttribute('aria-pressed') === 'true' && !document.hidden) startLive() }, liveRetry)
      }
    })
  } catch (e) {
    state.textContent = 'The live picture could not be loaded'
  }
}
function endLive() {
  if (stopLive) stopLive()
  stopLive = null
  $('liveVideo').classList.add('dim')
}
$('liveBtn').onclick = () => {
  const on = $('liveBtn').getAttribute('aria-pressed') !== 'true'
  $('liveBtn').setAttribute('aria-pressed', String(on))
  keep.set('live', on ? '1' : '0')
  if (on) startLive()
  else {
    clearTimeout(liveTimer)
    endLive()
    $('liveVideo').removeAttribute('src')
    $('liveVideo').load()
    $('liveState').hidden = false
    $('liveState').textContent = 'The live picture is off: no stream is pulled by this page'
  }
}
// A hidden page pulls no stream.
document.addEventListener('visibilitychange', () => {
  if ($('liveBtn').getAttribute('aria-pressed') !== 'true') return
  if (document.hidden) { clearTimeout(liveTimer); endLive() } else if (!stopLive) startLive()
})

// ---- Theme and tooltips ----

$('themeBtn').onclick = () => {
  const light = document.documentElement.dataset.theme !== 'light'
  if (light) document.documentElement.dataset.theme = 'light'
  else delete document.documentElement.dataset.theme
  keep.set('theme', light ? 'light' : 'dark')
}
{
  const tip = $('tip')
  let timer = 0
  const find = (t) => (t instanceof Element ? t.closest('[data-tip], button[aria-label]') : null)
  document.addEventListener('pointerover', (event) => {
    const el = find(event.target)
    clearTimeout(timer)
    if (!el) { tip.classList.remove('on'); return }
    timer = setTimeout(() => {
      tip.textContent = el.getAttribute('data-tip') || el.getAttribute('aria-label') || ''
      const box = el.getBoundingClientRect()
      const width = tip.offsetWidth
      const x = Math.max(8, Math.min(window.innerWidth - width - 8, box.left + box.width / 2 - width / 2))
      const below = box.bottom + 8 + tip.offsetHeight < window.innerHeight
      tip.style.transform = `translate(${Math.round(x)}px, ${Math.round(below ? box.bottom + 8 : box.top - 8 - tip.offsetHeight)}px)`
      tip.classList.add('on')
    }, 400)
  })
  document.addEventListener('pointerdown', () => { clearTimeout(timer); tip.classList.remove('on') })
}

// ---- Start ----

drawModes()
drawSettings()
drawRun()
drawTiles()
loadResults()
loadDevice()
listen()
window.addEventListener('resize', drawChart)
if (keep.get('live', '1') === '1') startLive()
else $('liveBtn').click()
