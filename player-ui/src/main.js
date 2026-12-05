// The page of Video Overlay: upload clips, choose where and how one plays inside the camera's
// picture, play it, and save presets an event rule of the camera can trigger. Plain JavaScript,
// no framework. The app's API is at ../api/.
import './style.css'
import './extra.css'

const API = '../api/'
const $ = (id) => document.getElementById(id)
const esc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c])
const fmt = (v, digits = 1) => (typeof v === 'number' && Number.isFinite(v) ? v.toFixed(digits) : '–')
const mb = (bytes) => (bytes >= 1073741824 ? (bytes / 1073741824).toFixed(1) + ' GB' : (bytes / 1048576).toFixed(bytes < 10485760 ? 1 : 0) + ' MB')

const SETTINGS = [
  { id: 'loop', title: 'At the end', options: [['0', 'Stop, picture back'], ['1', 'Start again']] },
  { id: 'opacity', title: 'Opacity', options: [['1', '100 %'], ['0.85', '85 %'], ['0.7', '70 %'], ['0.5', '50 %']] },
]
// The camera's own resolution, read from the app (api/info). It only gives the page the shape of
// the picture: where a clip plays is sent as fractions of the picture, which hold for every stream.
let picture = { width: 1920, height: 1080 }
const SMALLEST = 0.1 // of the picture's width

const keep = {
  get(name, fallback) { try { return localStorage.getItem('videooverlay.' + name) ?? fallback } catch (e) { return fallback } },
  set(name, value) { try { localStorage.setItem('videooverlay.' + name, value) } catch (e) { /* not kept */ } },
}
const settings = Object.fromEntries(SETTINGS.map((s) => [s.id, s.options.some(([v]) => v === keep.get(s.id, '')) ? keep.get(s.id) : s.options[0][0]]))

let info = null // the app
let media = { clips: [], used: 0, stores: [] }
let presets = []
let session = null // what plays, as the app reports it
let chosen = keep.get('clip', '')
let busy = false // a play or stop request is on its way
let told = 0 // the session whose error was shown
const uploads = new Map() // name -> { share: 0 to 1, what: 'Converting' or 'Uploading' }
let target = '' // the storage chosen in the upload dialog: 'sd' or 'flash'

// A changing query: AXIS OS blocks a client that repeats one URL too often.
const stamp = (url) => url + (url.includes('?') ? '&' : '?') + 'n=' + Date.now()
async function call(path, method = 'GET', body) {
  const response = await fetch(stamp(API + path), { method, body, cache: 'no-store', credentials: 'same-origin' })
  const answer = await response.json().catch(() => ({}))
  if (!response.ok) throw new Error(answer.error || 'The app answered ' + response.status)
  return answer
}
const running = () => !!session && (session.phase === 'starting' || session.phase === 'playing')
const clip = () => media.clips.find((c) => c.name === chosen)
function say(text, bad = false) {
  $('message').textContent = text
  $('message').classList.toggle('bad', bad)
}

// ---- Where the clip goes ----

// The area the clip plays in, in fractions of the picture: drawn over the live picture, moved by
// dragging it and sized by its corners. It keeps the shape of the clip, so nothing is stretched.
// "Full frame" fills the whole picture instead.
let area = { x: 0.25, y: 0.25, width: 0.5, height: 0.5 }
let full = keep.get('full', '1') === '1'
try { const kept = JSON.parse(keep.get('area', 'null')); if (kept && [kept.x, kept.y, kept.width, kept.height].every(Number.isFinite)) area = kept } catch (e) { /* the default */ }
// Height of an area of a given width, both as fractions, for the chosen clip.
function heightFor(width) {
  const video = clip()?.video
  const shape = video ? video.width / video.height : 16 / 9
  return (width * (picture.width / picture.height)) / shape
}
// Brings the area to the clip's shape and inside the picture.
function settle() {
  let width = Math.max(SMALLEST, Math.min(1, area.width))
  if (heightFor(width) > 1) width /= heightFor(width)
  area.width = width
  area.height = heightFor(width)
  area.x = Math.max(0, Math.min(1 - area.width, area.x))
  area.y = Math.max(0, Math.min(1 - area.height, area.y))
}
function rectangle() {
  if (full) return { x: 0, y: 0, width: 1, height: 1 }
  settle()
  return area
}
function playQuery() {
  const r = rectangle()
  const part = (v) => Math.max(0, Math.min(1, v)).toFixed(4)
  return `file=${encodeURIComponent(chosen)}&loop=${settings.loop}&x=${part(r.x)}&y=${part(r.y)}&width=${part(r.width)}&height=${part(r.height)}&opacity=${settings.opacity}`
}
function drawPlace() {
  const r = rectangle()
  const el = $('place')
  el.hidden = running() || !clip()
  el.classList.toggle('full', full)
  Object.assign(el.style, { left: r.x * 100 + '%', top: r.y * 100 + '%', width: r.width * 100 + '%', height: r.height * 100 + '%' })
  $('fullBtn').setAttribute('aria-pressed', String(full))
  $('fullBtn').disabled = running()
}
function keepArea() {
  keep.set('full', full ? '1' : '0')
  keep.set('area', JSON.stringify(area))
}
$('fullBtn').onclick = () => {
  full = !full
  keepArea()
  drawPlace()
}
// The frame is the camera's picture inside the pane: its shape, as large as fits.
function fitFrame() {
  const frame = $('frame')
  const pane = frame.parentElement
  const width = Math.min(pane.clientWidth, (pane.clientHeight * picture.width) / picture.height)
  const height = (width * picture.height) / picture.width
  Object.assign(frame.style, { width: width + 'px', height: height + 'px', left: (pane.clientWidth - width) / 2 + 'px', top: (pane.clientHeight - height) / 2 + 'px' })
}
new ResizeObserver(fitFrame).observe($('frame').parentElement)
// Dragging: the body moves the area, a corner sizes it against the opposite corner.
$('place').onpointerdown = (event) => {
  if (event.button !== 0) return
  event.preventDefault()
  const el = $('place')
  const frame = $('frame').getBoundingClientRect()
  const corner = event.target.dataset.corner || ''
  // From full frame a drag starts with the largest area of the clip's shape.
  if (full) { full = false; area = { x: 0, y: 0, width: 1, height: 1 }; settle(); area.x = (1 - area.width) / 2; area.y = (1 - area.height) / 2 }
  const start = { ...area, px: event.clientX, py: event.clientY }
  try { el.setPointerCapture(event.pointerId) } catch (e) { /* a pointer that cannot be captured still drags while it is over the area */ }
  el.onpointermove = (move) => {
    const dx = (move.clientX - start.px) / frame.width
    const dy = (move.clientY - start.py) / frame.height
    if (!corner) {
      area.x = start.x + dx
      area.y = start.y + dy
    } else {
      // The corner opposite to the dragged one stays where it is.
      const right = corner.includes('r'), bottom = corner.includes('b')
      const fixedX = right ? start.x : start.x + start.width
      const fixedY = bottom ? start.y : start.y + start.height
      const room = Math.min(right ? 1 - fixedX : fixedX, (bottom ? 1 - fixedY : fixedY) / heightFor(1))
      const wanted = Math.max(start.width + (right ? dx : -dx), (start.height + (bottom ? dy : -dy)) / heightFor(1))
      area.width = Math.max(SMALLEST, Math.min(room, wanted))
      area.height = heightFor(area.width)
      area.x = right ? fixedX : fixedX - area.width
      area.y = bottom ? fixedY : fixedY - area.height
    }
    drawPlace()
  }
  el.onpointerup = el.onpointercancel = () => {
    el.onpointermove = el.onpointerup = el.onpointercancel = null
    keepArea()
    drawPlace()
  }
  drawPlace()
}
// With the keyboard: arrows move it, with Shift they size it.
$('place').onkeydown = (event) => {
  const step = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }[event.key]
  if (!step) return
  event.preventDefault()
  if (full) { full = false; area = { x: 0, y: 0, width: 1, height: 1 } }
  if (event.shiftKey) area.width += (step[0] - step[1]) * 0.02
  else { area.x += step[0] * 0.01; area.y += step[1] * 0.01 }
  keepArea()
  drawPlace()
}

// ---- Clips ----

function about(c) {
  if (uploads.has(c.name)) return progress(uploads.get(c.name))
  if (c.state === 'converting') return `The camera converts it, ${Math.round((c.progress || 0) * 100)} %`
  if (c.state === 'waiting') return 'Waiting to be converted by the camera'
  if (c.notConverted) return c.notConverted
  if (c.problem) return c.problem
  if (c.advice) return c.advice
  if (!c.video) return mb(c.size)
  const v = c.video
  return `${v.width} × ${v.height}, ${fmt(v.fps, v.fps % 1 ? 2 : 0)} fps, ${fmt(v.seconds)} s, ${v.codec === 'mpeg2video' ? 'MPEG-2' : v.codec === 'h264' ? 'H.264' : v.codec}, ${mb(c.size)}${storeName(c.store)}`
}
const progress = (u) => `${u.what}, ${Math.round(u.share * 100)} %`
// Only said when there is a choice: with no SD card every clip is in the camera.
const storeName = (id) => (media.stores.filter((s) => s.available).length > 1 ? ', ' + (media.stores.find((s) => s.id === id)?.name || id) : '')
const storeText = (s) => (!s.available ? s.note || 'Not available'
  : s.id === 'flash' ? `${mb(s.free)} free of the ${mb(s.total)} clips may take here`
  : `${mb(s.free)} free of ${mb(s.total)}` + (s.used ? `, clips take ${mb(s.used)}` : ''))
const storeTitle = (s) => (s.name === 'Camera' ? 'Camera (built-in memory)' : s.name)
// How things stand with the storages: the room of each, and how many clips it holds.
function drawStores() {
  $('stores').innerHTML = media.stores.map((s) => {
    const fill = s.available && s.total ? Math.max(0, Math.min(1, 1 - s.free / s.total)) : 0
    const count = media.clips.filter((c) => c.store === s.id).length
    return `<div class="row store${s.available ? '' : ' off'}">` +
      `<span class="grow"><span class="title">${esc(storeTitle(s))}</span><span class="sub">${esc(storeText(s))}</span>` +
      (s.available ? `<span class="meter"><i style="width:${fill * 100}%"></i></span>` : '') + '</span>' +
      (s.available ? `<span class="count">${count} ${count === 1 ? 'clip' : 'clips'}</span>` : '') + '</div>'
  }).join('')
}
function drawClips() {
  const rows = media.clips.map((c) =>
    `<div class="row clip${c.problem || c.advice || c.notConverted ? ' bad' : ''}" role="radio" tabindex="0" aria-checked="${c.name === chosen}" data-clip="${esc(c.name)}">` +
    `<span class="grow"><span class="title">${esc(c.name)}</span><span class="sub">${esc(about(c))}</span></span>` +
    `<button class="pill tiny" data-delete="${esc(c.name)}" aria-label="Delete ${esc(c.name)}">Delete</button>` +
    (uploads.has(c.name) ? `<span class="bar" style="width:${uploads.get(c.name).share * 100}%"></span>` : c.state === 'converting' ? `<span class="bar" style="width:${(c.progress || 0) * 100}%"></span>` : '') + '</div>')
  for (const [name, u] of uploads) {
    if (!media.clips.some((c) => c.name === name)) rows.push(`<div class="row"><span class="grow"><span class="title">${esc(name)}</span><span class="sub">${esc(progress(u))}</span></span><span class="bar" style="width:${u.share * 100}%"></span></div>`)
  }
  $('clips').innerHTML = rows.join('') || '<p class="empty">No clip yet. Upload any video: the camera converts it to the format it plays best.</p>'
  $('uploadBtn').disabled = uploads.size > 0
  drawStores()
}
// A clip the camera has not finished converting cannot be played yet.
const pending = (c) => !!c && (c.state === 'waiting' || c.state === 'converting')
let mediaTimer = 0
async function loadMedia() {
  media = await call('media')
  // While the camera converts, the list is read again to show how far it is.
  clearTimeout(mediaTimer)
  if (media.clips.some(pending)) mediaTimer = setTimeout(() => loadMedia().catch(() => undefined), 2000)
  if (!clip() && media.clips.length) chosen = (media.clips.find((c) => !c.problem) || media.clips[0]).name
  drawClips(); drawRun(); drawPlace()
}
$('clips').onclick = async (event) => {
  const del = event.target.closest('[data-delete]')
  if (del) {
    try { await call('media/' + encodeURIComponent(del.dataset.delete), 'DELETE'); say('Deleted ' + del.dataset.delete) } catch (e) { say(e.message, true) }
    await loadMedia().catch(() => undefined)
    await loadPresets().catch(() => undefined)
    return
  }
  const row = event.target.closest('[data-clip]')
  if (!row) return
  chosen = row.dataset.clip
  keep.set('clip', chosen)
  drawClips(); drawRun(); drawPlace()
}
$('clips').onkeydown = (event) => {
  if ((event.key === 'Enter' || event.key === ' ') && event.target.matches('[data-clip]')) { event.preventDefault(); event.target.click() }
}

// ---- Upload: a dialog in two steps, the file, then where it is kept ----

let picked = null // the file chosen in the dialog
const fitsIn = (s, file, name) => s.available && file.size <= s.free + (media.clips.find((c) => c.name === name && c.store === s.id)?.size || 0)
const plainName = (file) => file.name.replace(/[^A-Za-z0-9._-]+/g, '_').slice(-100).replace(/^\.+/, '') || 'clip'
function drawUpload() {
  const second = !!picked
  $('stepFile').hidden = second
  $('stepStore').hidden = !second
  $('uploadBack').hidden = $('uploadGo').hidden = !second
  $('uploadStep').textContent = second ? '2 of 2' : '1 of 2'
  if (!second) return
  const name = plainName(picked)
  $('uploadFile').textContent = `${picked.name}, ${mb(picked.size)}. Where shall it be kept?`
  if (!media.stores.some((s) => s.id === target && fitsIn(s, picked, name))) target = media.stores.find((s) => fitsIn(s, picked, name))?.id || ''
  $('uploadStores').innerHTML = media.stores.map((s) => {
    const ok = fitsIn(s, picked, name)
    const sub = s.available && !ok ? `Too little room for this file: ${mb(s.free)} free` : storeText(s)
    return `<div class="row clip store${ok ? '' : ' off'}" role="radio" tabindex="${ok ? 0 : -1}" aria-checked="${s.id === target}" aria-disabled="${!ok}" data-store="${s.id}">` +
      `<span class="grow"><span class="title">${esc(storeTitle(s))}</span><span class="sub">${esc(sub)}</span></span></div>`
  }).join('')
  $('uploadGo').disabled = !target
}
function pick(file) {
  if (!file) return
  picked = file
  loadMedia().catch(() => undefined).then(drawUpload)
  drawUpload()
}
$('uploadBtn').onclick = () => { picked = null; drawUpload(); $('uploadDialog').showModal() }
$('uploadCancel').onclick = () => $('uploadDialog').close()
$('uploadBack').onclick = () => { picked = null; drawUpload() }
$('drop').onclick = () => $('file').click()
$('drop').onkeydown = (event) => { if (event.key === 'Enter' || event.key === ' ') { event.preventDefault(); $('file').click() } }
$('file').onchange = () => { const file = $('file').files[0]; $('file').value = ''; pick(file) }
for (const type of ['dragenter', 'dragover', 'dragleave', 'drop']) {
  $('uploadDialog').addEventListener(type, (event) => {
    event.preventDefault()
    $('drop').classList.toggle('over', type === 'dragenter' || type === 'dragover')
    if (type === 'drop') pick(event.dataTransfer?.files?.[0])
  })
}
$('uploadStores').onclick = (event) => {
  const row = event.target.closest('[data-store]')
  if (!row || row.getAttribute('aria-disabled') === 'true') return
  target = row.dataset.store
  drawUpload()
}
$('uploadStores').onkeydown = (event) => {
  if ((event.key === 'Enter' || event.key === ' ') && event.target.matches('[data-store]')) { event.preventDefault(); event.target.click() }
}
$('uploadGo').onclick = () => {
  const file = picked
  const to = media.stores.find((s) => s.id === target && s.available)
  $('uploadDialog').close()
  if (file && to) send(file, to)
}

// Sends a file to the camera piece by piece as its bytes arrive.
function sender(name, to, size) {
  const piece = Math.min(info?.pieceLimit || 4194304, 4194304)
  let held = new Blob([])
  let offset = 0
  async function flush(all) {
    while (held.size >= piece || (all && (held.size > 0 || offset === 0))) {
      const part = held.slice(0, piece)
      held = held.slice(piece)
      await call(`media/${encodeURIComponent(name)}?offset=${offset}` + (offset === 0 ? `&store=${to.id}&size=${Math.round(size)}` : ''), 'PUT', part)
      offset += part.size
    }
  }
  return {
    add(parts) { held = new Blob([held, ...parts]); return flush(false) },
    end: () => flush(true),
    get sent() { return offset },
  }
}
function fits(size, name, to) {
  // A clip of the same name in the same storage is replaced and gives its room back.
  const old = media.clips.find((c) => c.name === name && c.store === to.id)?.size || 0
  if (size <= to.free + old) return
  throw new Error(`it needs ${mb(size)}, but only ${mb(to.free + old)} are free in "${to.name}". Delete a clip` + (media.stores.filter((s) => s.available).length > 1 ? ' or choose the other storage.' : '.'))
}
async function sendAsItIs(file, name, to, onShare) {
  fits(file.size, name, to)
  const out = sender(name, to, file.size)
  const step = 4194304
  try {
    for (let offset = 0; offset < file.size; offset += step) {
      await out.add([file.slice(offset, offset + step)])
      onShare(Math.min(1, (offset + step) / file.size))
    }
    await out.end()
  } catch (e) {
    if (out.sent > 0) await call('media/' + encodeURIComponent(name), 'DELETE').catch(() => undefined)
    throw e
  }
}
async function send(file, to) {
  if (uploads.size) return
  const name = plainName(file)
  const state = { share: 0, what: 'Uploading' }
  try {
    uploads.set(name, state)
    drawClips()
    await sendAsItIs(file, name, to, (share) => { state.share = share; drawClips() })
    chosen = name
    keep.set('clip', chosen)
    say('Uploaded ' + name + '. The camera converts it now if it has to.')
  } catch (e) {
    say('Upload of ' + file.name + ': ' + e.message, true)
  }
  uploads.delete(name)
  await loadMedia().catch(() => undefined)
  drawClips()
}

// ---- Settings ----

function drawSettings() {
  $('settings').innerHTML = SETTINGS.map((s) =>
    `<label class="row"><span class="grow"><span class="title">${esc(s.title)}</span></span>` +
    `<select data-setting="${s.id}">` +
    s.options.map(([value, text]) => `<option value="${value}"${settings[s.id] === value ? ' selected' : ''}>${esc(text)}</option>`).join('') + '</select></label>').join('')
}
$('settings').onchange = (event) => {
  const select = event.target.closest('[data-setting]')
  if (!select) return
  settings[select.dataset.setting] = select.value
  keep.set(select.dataset.setting, select.value)
  drawSettings(); drawPlace()
}

// ---- Play and stop ----

const ICON = {
  play: '<svg width="20" height="20" viewBox="0 0 24 24"><path fill="currentColor" d="M8,5.14V19.14L19,12.14L8,5.14Z"/></svg>',
  stop: '<svg width="20" height="20" viewBox="0 0 24 24"><path fill="currentColor" d="M18,18H6V6H18V18Z"/></svg>',
}
function drawRun() {
  const on = running()
  const button = $('runBtn')
  button.innerHTML = on ? ICON.stop + 'Stop' : ICON.play + 'Play'
  button.classList.toggle('danger', on)
  button.classList.toggle('primary', !on)
  const c = clip()
  button.disabled = busy || (!on && (!c || !!c.problem || pending(c) || uploads.has(chosen) || !info?.overlay))
  const badge = $('runBadge')
  badge.classList.toggle('on', on)
  badge.textContent = on ? session.play.file : session?.phase === 'error' ? 'Error' : 'Idle'
  const s = session
  const tiles = [
    ['State', !s ? 'Idle' : { starting: 'Starting', playing: 'Playing', ended: 'Ended', stopped: 'Stopped', error: 'Error' }[s.phase] || s.phase, s?.phase === 'error' ? 'bad' : ''],
    ['Pictures a second', on ? fmt(s.fps) : '–', on && s.video && s.fps > 0 && s.fps < s.video.fps - 1.5 ? 'bad' : ''],
    ['Share of the CPU', on && s.cpu ? fmt(s.cpu) + ' <small>% of ' + (info?.cores || 4) + ' cores</small>' : '–', on && s.cpu > 30 ? 'bad' : ''],
    ['Shown', s ? String(s.shown) : '–', ''],
    ['Not shown', s ? String(s.dropped) : '–', s && s.dropped > 0 ? 'bad' : ''],
    ['Memory', on && s.memoryMb ? fmt(s.memoryMb, 0) + ' <small>MB</small>' : '–', ''],
  ]
  $('tiles').innerHTML = tiles.map(([k, v, c2]) => `<div class="tile ${c2}"><span class="k">${k}</span><span class="v">${v}</span></div>`).join('')
  // Once per clip: the next message of the page must not be written over twice a second.
  if (s?.phase === 'error' && s.error && told !== s.id) { told = s.id; say(s.error, true) }
}
$('runBtn').onclick = async () => {
  busy = true
  drawRun()
  try {
    session = (await call(running() ? 'stop' : 'play?' + playQuery(), 'POST')).session
    say('')
  } catch (e) { say(e.message, true) }
  busy = false
  drawRun(); drawPlace()
}

// ---- Presets ----

function describe(p) {
  if (!p.play) return p.problem || 'Cannot be played'
  const r = p.play
  const where = r.width > 0.99 && r.height > 0.99 ? 'whole picture' : `${Math.round(r.width * 100)} % wide at ${Math.round(r.x * 100)}, ${Math.round(r.y * 100)} %`
  return `${r.file}, ${where}, ${r.loop ? 'loops' : 'once'}${r.opacity < 1 ? ', ' + Math.round(r.opacity * 100) + ' %' : ''}`
}
function drawPresets() {
  $('presets').innerHTML = presets.map((p) =>
    `<div class="row${p.play ? '' : ' clip bad'}"><span class="grow"><span class="title">${esc(p.name)}</span><span class="sub">${esc(describe(p))}</span></span>` +
    `<button class="pill tiny go" data-trigger="${esc(p.name)}"${p.play ? '' : ' disabled'}>Play</button>` +
    `<button class="pill tiny" data-forget="${esc(p.name)}" aria-label="Delete preset ${esc(p.name)}">Delete</button></div>`).join('') ||
    '<p class="empty">No preset yet. Set up a clip above, name it and save.</p>'
  const first = presets.find((p) => p.play)
  $('triggerNote').hidden = !first
  if (first) $('triggerUrl').textContent = `${location.origin}/local/videooverlay/api/trigger/${first.name}`
}
async function loadPresets() {
  presets = await call('presets')
  drawPresets()
}
$('presets').onclick = async (event) => {
  const trigger = event.target.closest('[data-trigger]')
  const forget = event.target.closest('[data-forget]')
  try {
    if (trigger) { session = (await call('trigger/' + encodeURIComponent(trigger.dataset.trigger), 'POST')).session; say(''); drawRun(); drawPlace() }
    if (forget) { await call('presets/' + encodeURIComponent(forget.dataset.forget), 'DELETE'); await loadPresets() }
  } catch (e) { say(e.message, true) }
}
$('saveBtn').onclick = async () => {
  const name = $('presetName').value.trim().replace(/[^A-Za-z0-9._-]+/g, '-').replace(/^\.+/, '')
  if (!name) { say('Give the preset a name first', true); $('presetName').focus(); return }
  if (!clip()) { say('Choose a clip first', true); return }
  try {
    await call(`presets/${encodeURIComponent(name)}?${playQuery()}`, 'PUT')
    $('presetName').value = ''
    say('Saved the preset ' + name)
    await loadPresets()
  } catch (e) { say(e.message, true) }
}

// ---- The live stream of the app: twice a second what is playing ----

let events = null
function listen() {
  if (events) events.close()
  events = new EventSource(API + 'events?n=' + Date.now())
  events.onmessage = (event) => {
    const before = running()
    session = JSON.parse(event.data).session
    if (!busy) drawRun()
    if (before !== running()) { drawPlace(); loadMedia().catch(() => undefined) }
  }
  events.onerror = () => { events.close(); events = null; setTimeout(listen, 3000) }
}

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
    stopLive = play(video, picture, (event) => {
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
        liveTimer = setTimeout(() => { if (!document.hidden) startLive() }, liveRetry)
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
// A hidden page pulls no stream.
document.addEventListener('visibilitychange', () => {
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


// ---- The left side: clips over storage, with a bar between them to size the two ----

{
  let share = Number(keep.get('split', '0.5'))
  const apply = () => {
    share = Math.max(0.2, Math.min(0.8, Number.isFinite(share) ? share : 0.5))
    $('clipsPane').style.flex = `${share} 1 0`
    $('storagePane').style.flex = `${1 - share} 1 0`
    $('resizer').setAttribute('aria-valuenow', String(Math.round(share * 100)))
  }
  const bar = $('resizer')
  bar.onpointerdown = (event) => {
    event.preventDefault()
    try { bar.setPointerCapture(event.pointerId) } catch (e) { /* drags while the pointer is over the bar */ }
    const box = $('left').getBoundingClientRect()
    bar.onpointermove = (move) => { share = (move.clientY - box.top) / box.height; apply() }
    bar.onpointerup = bar.onpointercancel = () => { bar.onpointermove = bar.onpointerup = bar.onpointercancel = null; keep.set('split', String(share)) }
  }
  bar.ondblclick = () => { share = 0.5; apply(); keep.set('split', '0.5') }
  bar.onkeydown = (event) => {
    const step = { ArrowUp: -0.05, ArrowDown: 0.05 }[event.key]
    if (!step) return
    event.preventDefault()
    share += step
    apply()
    keep.set('split', String(share))
  }
  apply()
}

// ---- Start ----

fitFrame()
drawSettings()
drawRun()
drawClips()
drawPresets()
call('info').then((answer) => {
  info = answer
  if (info.picture?.width > 0 && info.picture?.height > 0) picture = info.picture
  fitFrame(); drawPlace()
  // The live picture is asked for in the camera's own resolution.
  startLive()
  if (!info.overlay) say('This camera has no overlay library the app can use: ' + (info.overlayError || ''), true)
  drawRun()
}).catch((e) => say(e.message, true))
loadMedia().catch((e) => say(e.message, true))
loadPresets().catch(() => undefined)
listen()
