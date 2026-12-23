# Draws docs/banner.html as docs/banner.png, with the browser that comes with Windows and without a window.
# The pictures in it come first: cargo test -p api-er -- --ignored take_the_pictures
param([string]$Page = 'banner', [int]$Width = 1600, [int]$Height = 960)
$docs = Join-Path (Split-Path $PSScriptRoot) 'docs'
$out = Join-Path $docs "$Page.png"
$from = 'file:///' + (Join-Path $docs "$Page.html").Replace('\', '/').Replace(' ', '%20')
$own = Join-Path $env:TEMP 'api-er-banner'
$edge = "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe"
$p = Start-Process $edge -PassThru -WindowStyle Hidden -ArgumentList '--headless=new', "--user-data-dir=`"$own`"",
    '--allow-file-access-from-files', '--hide-scrollbars', '--default-background-color=00000000',
    '--force-device-scale-factor=2', "--window-size=$Width,$Height", "--screenshot=`"$out`"", $from
if (-not $p.WaitForExit(60000)) { $p.Kill(); throw 'The browser did not finish' }
"$out, $([math]::Round((Get-Item $out).Length / 1KB)) KB"
