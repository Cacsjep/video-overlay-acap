// Sends a video file to the player app (Video Overlay) on the camera, in pieces of 4 MB through the camera's
// web server:  node scripts/upload.mjs <file> [name on the camera]
// The file lands in the app's localdata/media folder (the camera's own flash, so keep clips short).
import { execFileSync } from 'node:child_process'
import { closeSync, mkdtempSync, openSync, readFileSync, readSync, statSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { basename, dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const root = join(dirname(fileURLToPath(import.meta.url)), '..')
const env = {}
for (const line of readFileSync(join(root, 'camera.env'), 'utf8').split(/\r?\n/)) {
  const m = /^\s*([A-Za-z_]+)\s*[:=]\s*(.*)$/.exec(line)
  if (m) env[m[1].toLowerCase()] = m[2].trim()
}
// --app=overlaybench sends it to the benchmark app instead of the player.
const app = (process.argv.find((a) => a.startsWith('--app=')) || '--app=videooverlay').slice(6)
const [file, as] = process.argv.slice(2).filter((a) => !a.startsWith('--'))
if (!file) {
  console.error('Usage: node scripts/upload.mjs <file> [name on the camera]')
  process.exit(2)
}
const name = as ?? basename(file)
const size = statSync(file).size
if (!size) {
  console.error(`${file} is empty`)
  process.exit(1)
}
const piece = join(mkdtempSync(join(tmpdir(), 'upload-')), 'piece')
const PIECE = 4 * 1024 * 1024
const input = openSync(file, 'r')
const buffer = Buffer.alloc(PIECE)
const started = Date.now()
for (let offset = 0; offset < size; ) {
  const length = readSync(input, buffer, 0, PIECE, offset)
  writeFileSync(piece, buffer.subarray(0, length))
  // The offset makes every address different, which AXIS OS wants (System.PreventDoSAttack).
  const url = `https://${env.ip}/local/${app}/api/media/${encodeURIComponent(name)}?offset=${offset}`
  const answer = JSON.parse(execFileSync('curl', ['-sS', '-k', '-m', '120', '--anyauth', '-u', `${env.username}:${env.password}`, '-X', 'PUT', '-H', 'Content-Type: application/octet-stream', '-H', 'Expect:', '--data-binary', `@${piece}`, url], { encoding: 'utf8' }))
  if (answer.error) {
    console.error(`At ${offset}: ${answer.error}`)
    process.exit(1)
  }
  offset += length
  process.stdout.write(`\r${name}: ${(offset / 1048576).toFixed(1)} of ${(size / 1048576).toFixed(1)} MB`)
}
closeSync(input)
console.log(`, ${((size / 1048576) / ((Date.now() - started) / 1000)).toFixed(1)} MB/s`)
