import { defineConfig } from 'vite'
import { readFileSync } from 'node:fs'

// The page is served by the app under <app>/ui/ and calls ../api/. `npm run dev` serves it at
// http://localhost:5176/ with hot reload and sends /api and the video socket to the app installed
// on the camera of ../camera.env, so UI changes need no redeploy.
export default defineConfig(({ command }) => {
  if (command === 'build') return { base: './', build: { target: 'es2022', chunkSizeWarningLimit: 2000 } }
  const env = {}
  for (const line of readFileSync('../camera.env', 'utf8').split(/\r?\n/)) {
    const m = /^\s*([A-Za-z_]+)\s*[:=]\s*(.*)$/.exec(line)
    if (m) env[m[1].toLowerCase()] = m[2].trim()
  }
  const origin = 'https://' + env.ip
  const camera = { target: origin, changeOrigin: true, secure: false, auth: env.username + ':' + env.password, headers: { Origin: origin } }
  return {
    base: './',
    server: {
      port: 5176,
      proxy: {
        '/api': { ...camera, rewrite: (path) => '/local/videooverlay' + path },
        '/axis-cgi': camera,
        '/rtsp-over-websocket': { ...camera, ws: true },
      },
    },
  }
})
