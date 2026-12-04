// A small RTSP client that only measures: it plays the camera's video over the RTSP connection
// itself (RTP interleaved in TCP), counts frames and bytes per second and throws the video away.
// A frame ends with the RTP packet that has the marker bit set.
import net from 'node:net'
import { createHash } from 'node:crypto'

const md5 = (text) => createHash('md5').update(text).digest('hex')

/**
 * Starts pulling `rtsp://host/path`. Returns { stop() } where stop() ends the stream and gives
 * { seconds: [{ t, frames, kbit }], frames, bytes, duration, fps, kbit, maxGapMs, gaps, error }.
 * `gaps` counts frames that came more than 1.5 frame times after the one before (RTP timestamps).
 */
export function pull({ host, port = 554, path, username, password, nominalFps = 25 }) {
  const url = `rtsp://${host}:${port}${path}`
  const socket = net.connect(port, host)
  let buffer = Buffer.alloc(0)
  let cseq = 0
  let session = null
  let auth = null // { realm, nonce }
  const waiting = [] // resolvers of responses, in order
  const stats = { seconds: [], frames: 0, bytes: 0, maxGapMs: 0, gaps: 0, error: null }
  let started = 0
  let current = null
  let lastTimestamp = null
  let keepalive = null
  let failed = null

  const authorization = (method, uri) => {
    if (!auth) return ''
    const response = md5(`${md5(`${username}:${auth.realm}:${password}`)}:${auth.nonce}:${md5(`${method}:${uri}`)}`)
    return `Authorization: Digest username="${username}", realm="${auth.realm}", nonce="${auth.nonce}", uri="${uri}", response="${response}"\r\n`
  }

  const send = (method, uri, headers = '') =>
    new Promise((resolve, reject) => {
      waiting.push({ resolve, reject })
      socket.write(`${method} ${uri} RTSP/1.0\r\nCSeq: ${++cseq}\r\nUser-Agent: overlaybench\r\n${session ? `Session: ${session}\r\n` : ''}${authorization(method, uri)}${headers}\r\n`)
    })

  // A request, answered again with the login if the camera asks for one.
  const request = async (method, uri, headers) => {
    let answer = await send(method, uri, headers)
    if (answer.status === 401) {
      const digest = (answer.headers['www-authenticate'] || []).find((v) => /^digest/i.test(v))
      if (!digest) throw new Error('The camera wants a login this client does not know (no digest)')
      auth = { realm: /realm="([^"]*)"/.exec(digest)?.[1] ?? '', nonce: /nonce="([^"]*)"/.exec(digest)?.[1] ?? '' }
      answer = await send(method, uri, headers)
    }
    if (answer.status !== 200) throw new Error(`${method} answered ${answer.status}`)
    return answer
  }

  const packet = (channel, data) => {
    if (channel !== 0 || data.length < 12) return
    const now = Date.now()
    if (!started) started = now
    const second = Math.floor((now - started) / 1000)
    if (!current || current.t !== second) {
      if (current) stats.seconds.push(current)
      current = { t: second, frames: 0, bytes: 0 }
    }
    current.bytes += data.length - 12
    stats.bytes += data.length - 12
    if (data[1] & 0x80) {
      current.frames++
      stats.frames++
      const timestamp = data.readUInt32BE(4)
      if (lastTimestamp !== null) {
        const ms = (((timestamp - lastTimestamp) >>> 0) / 90000) * 1000
        if (ms < 10000) {
          stats.maxGapMs = Math.max(stats.maxGapMs, ms)
          if (ms > 1500 / nominalFps) stats.gaps++
        }
      }
      lastTimestamp = timestamp
    }
  }

  socket.on('data', (chunk) => {
    buffer = buffer.length ? Buffer.concat([buffer, chunk]) : chunk
    for (;;) {
      if (buffer.length < 4) return
      if (buffer[0] === 0x24) {
        const length = buffer.readUInt16BE(2)
        if (buffer.length < 4 + length) return
        packet(buffer[1], buffer.subarray(4, 4 + length))
        buffer = buffer.subarray(4 + length)
        continue
      }
      // A response in text.
      const end = buffer.indexOf('\r\n\r\n')
      if (end < 0) return
      const head = buffer.subarray(0, end).toString('latin1').split('\r\n')
      const headers = {}
      for (const line of head.slice(1)) {
        const at = line.indexOf(':')
        if (at > 0) (headers[line.slice(0, at).trim().toLowerCase()] ??= []).push(line.slice(at + 1).trim())
      }
      const length = Number(headers['content-length']?.[0] ?? 0)
      if (buffer.length < end + 4 + length) return
      const body = buffer.subarray(end + 4, end + 4 + length).toString('utf8')
      buffer = buffer.subarray(end + 4 + length)
      const status = Number(head[0].split(' ')[1])
      const next = waiting.shift()
      if (next) next.resolve({ status, headers, body })
    }
  })
  const fail = (error) => {
    failed = failed || error
    stats.error = stats.error || String(error.message || error)
    for (const w of waiting.splice(0)) w.reject(failed)
  }
  socket.on('error', fail)
  socket.on('close', () => fail(new Error('The camera closed the RTSP connection')))

  const ready = (async () => {
    await new Promise((resolve, reject) => { socket.once('connect', resolve); socket.once('error', reject) })
    const described = await request('DESCRIBE', url, 'Accept: application/sdp\r\n')
    const base = (described.headers['content-base']?.[0] ?? url).replace(/\/?$/, '/')
    // The control address of the video track.
    const video = described.body.split(/\r?\nm=/).find((part) => part.startsWith('video'))
    const control = /a=control:(\S+)/.exec(video ?? '')?.[1]
    if (!control) throw new Error('The stream description names no video track')
    const track = /^rtsp:/i.test(control) ? control : base + control
    const setup = await request('SETUP', track, 'Transport: RTP/AVP/TCP;unicast;interleaved=0-1\r\n')
    session = (setup.headers['session']?.[0] ?? '').split(';')[0]
    await request('PLAY', base.replace(/\/$/, ''), 'Range: npt=0.000-\r\n')
    keepalive = setInterval(() => { send('OPTIONS', url).catch(() => undefined) }, 20000)
  })()
  ready.catch(fail)

  return {
    ready,
    stop() {
      clearInterval(keepalive)
      if (current) stats.seconds.push(current)
      socket.destroy()
      // The first and the last second are partial: the averages leave them out when there are more.
      const whole = stats.seconds.length > 4 ? stats.seconds.slice(1, -1) : stats.seconds
      const frames = whole.reduce((sum, s) => sum + s.frames, 0)
      const bytes = whole.reduce((sum, s) => sum + s.bytes, 0)
      return {
        seconds: stats.seconds.map((s) => ({ t: s.t, frames: s.frames, kbit: Math.round((s.bytes * 8) / 1000) })),
        frames: stats.frames,
        bytes: stats.bytes,
        duration: whole.length,
        fps: whole.length ? frames / whole.length : 0,
        minFps: whole.length ? Math.min(...whole.map((s) => s.frames)) : 0,
        kbit: whole.length ? (bytes * 8) / 1000 / whole.length : 0,
        maxGapMs: stats.maxGapMs,
        gaps: stats.gaps,
        error: stats.error,
      }
    },
  }
}
