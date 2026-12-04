// The camera's live picture: RTSP over the camera's own WebSocket (/rtsp-over-websocket), played
// with Media Source Extensions by media-stream-library. Loaded only when the live view is opened.
// The browser is already logged in to the camera, and the WebSocket uses the same login.
import { pipelines } from 'media-stream-library'

/**
 * Starts playing the camera's first video channel into a video element. `on` is told 'playing',
 * 'closed' (the stream broke or never came) or 'unsupported' (not H.264). Returns a function that stops it.
 * The stream has the camera's own resolution: an overlay is drawn in pixels of the stream, so this
 * is the picture other viewers get by default.
 */
export function play(el, on) {
  let done = false
  const report = (event) => { if (!done) on(event) }
  const closed = () => report('closed')
  el.autoplay = true
  el.muted = true
  const ws = (location.protocol === 'https:' ? 'wss://' : 'ws://') + location.host + '/rtsp-over-websocket'
  const rtsp = 'rtsp://' + location.hostname + '/axis-media/media.amp?videocodec=h264&camera=1&resolution=1920x1080'
  const pipeline = new pipelines.Html5VideoPipeline({ ws: { uri: ws }, rtsp: { uri: rtsp }, mediaElement: el })
  pipeline.onSdp = (sdp) => {
    const video = sdp && sdp.media && sdp.media.find((m) => m.type === 'video')
    const name = String((video && video.rtpmap && video.rtpmap.encodingName) || '').toUpperCase()
    if (name && name !== 'H264') report('unsupported')
  }
  // The library sets the element's source when the first frames arrive, and never starts it itself.
  const start = () => el.play().catch(() => undefined)
  pipeline.onSourceOpen = start
  pipeline.onServerClose = closed
  if (pipeline.rtsp) pipeline.rtsp.onError = closed
  pipeline.ready
    .then(() => {
      // Stopped while the socket was opening: close it now, or it streams on unseen.
      if (done) return pipeline.close()
      pipeline.rtsp.play()
    })
    .catch(closed)
  const playing = () => report('playing')
  el.addEventListener('playing', playing)
  // A stream that stops delivering without closing: no progress for 10 seconds counts as broken.
  let last = el.currentTime, idle = 0
  const watchdog = setInterval(() => {
    if (el.paused && el.readyState >= 2) start()
    if (el.currentTime !== last) { last = el.currentTime; idle = 0 }
    else if (++idle >= 5) closed()
  }, 2000)
  return () => {
    done = true
    clearInterval(watchdog)
    el.removeEventListener('playing', playing)
    try { pipeline.close() } catch (e) { /* already closed */ }
  }
}
