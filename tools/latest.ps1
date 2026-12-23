# Fetch from GitHub, build the newest open branch and run it. For trying work done elsewhere.
#   tools\latest.ps1             the newest branch with work main does not have, else main
#   tools\latest.ps1 -Branch x   that branch
#   tools\latest.ps1 -Shortcut   put a shortcut to this on the desktop
# It builds in its own worktree (target\latest), so the checkout you work in is never touched.
param([string]$Branch, [switch]$Shortcut)

$repo = Split-Path $PSScriptRoot
$tree = "$repo\target\latest"
$exe = "$repo\target\release\api-er.exe"

function Stop-Here($why) {
    Write-Host "`n$why" -ForegroundColor Red
    Read-Host 'Press Enter to close' | Out-Null
    exit 1
}

if ($Shortcut) {
    $link = (New-Object -ComObject WScript.Shell).CreateShortcut("$([Environment]::GetFolderPath('Desktop'))\api-er latest.lnk")
    $link.TargetPath = "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe"
    $link.Arguments = "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`""
    $link.WorkingDirectory = $repo
    $link.IconLocation = "$exe,0"
    $link.Description = 'Fetch, build and run the newest api-er branch'
    $link.Save()
    Write-Host "Made $($link.FullName)"
    exit
}

Set-Location $repo
Write-Host 'Getting the latest from GitHub...'
git fetch --prune --quiet origin
if ($LASTEXITCODE) { Write-Host 'Could not reach GitHub. Using what was fetched last time.' -ForegroundColor Yellow }

if (-not $Branch) {
    $Branch = 'main'
    $main = git rev-parse 'origin/main^{tree}'
    foreach ($b in git for-each-ref --sort=-committerdate --format='%(refname:lstrip=3)' refs/remotes/origin) {
        if ($b -in 'HEAD', 'main') { continue }
        # Open means: merging it would still change main. Holds for squash merges too.
        # All of its output, then the first line: `Select-Object -First` stops git early, which looks like a failure.
        $merged = @(git merge-tree --write-tree origin/main "origin/$b")[0]
        if ($LASTEXITCODE -or $merged -ne $main) { $Branch = $b; break }
    }
}
git rev-parse --verify --quiet "origin/$Branch" | Out-Null
if ($LASTEXITCODE) { Stop-Here "There is no branch '$Branch' on GitHub." }

git worktree prune
if (Test-Path "$tree\.git") {
    git -C $tree checkout --quiet --force --detach "origin/$Branch"
} else {
    git worktree add --quiet --force --detach $tree "origin/$Branch"
}
if ($LASTEXITCODE) { Stop-Here 'Could not check out the branch. The lines above say why.' }
Write-Host "`n$Branch" -ForegroundColor Cyan
# No pager: it would stop and wait for a key.
git --no-pager -C $tree log -3 --format='  %h  %s  (%cr)'

# Windows keeps a running exe locked, so the build could not replace it.
while (Get-Process api-er -ErrorAction SilentlyContinue | Where-Object Path -eq $exe) {
    Read-Host "`nQuit api-er, also from its icon beside the clock, then press Enter" | Out-Null
}

Write-Host "`nBuilding, a few minutes when something changed..."
$env:CARGO_TARGET_DIR = "$repo\target"
Set-Location $tree
cargo build --release --locked -p api-er
if ($LASTEXITCODE) { Stop-Here 'The build failed. Copy the lines above into the session that made the change.' }
Start-Process $exe -WorkingDirectory $repo
