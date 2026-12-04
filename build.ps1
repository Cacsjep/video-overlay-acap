# Builds both ACAPs into build\*.eap, Video Overlay (the player) and Overlay Bench (the benchmark
# app): the pages (player-ui/ and ui/, with Node), then the binaries and the
# packages inside the build container (Docker; no folder is shared with it).
# Then .\deploy.ps1 installs it on the camera named in camera.env.
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

# Asked this way because a failing native command with redirected errors stops Windows PowerShell 5.1.
if (-not (docker images -q overlaybench-build)) {
  Write-Host 'Building the build image (once, takes a few minutes)'
  docker build -t overlaybench-build .
  if ($LASTEXITCODE) { throw 'docker build failed' }
}
Write-Host '1/2 Pages'
foreach ($page in 'ui', 'player-ui') {
  Push-Location $page
  try {
    if (-not (Test-Path node_modules)) { npm install --no-audit --no-fund; if ($LASTEXITCODE) { throw 'npm install failed' } }
    npm run build
    if ($LASTEXITCODE) { throw "$page build failed" }
  } finally { Pop-Location }
}
Write-Host '2/2 Binaries and packages'
bash scripts/docker-build.sh
if ($LASTEXITCODE) { throw 'build failed' }
Get-ChildItem build -Filter *.eap | ForEach-Object { Write-Host "Built $($_.FullName)" }
