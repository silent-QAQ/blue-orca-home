param([string]$OrcaPath, [string]$Python = 'python')
$ErrorActionPreference = 'Stop'
$project = Split-Path -Parent $PSScriptRoot
if (!$OrcaPath) {
    $OrcaPath = @('target/release/orca.exe','target/debug/orca.exe','orca.exe') |
        ForEach-Object { Join-Path $project $_ } | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
    if (!$OrcaPath) {
        $installed = Get-Command orca.exe -CommandType Application -ErrorAction SilentlyContinue
        if (!$installed) { throw 'orca.exe was not found. Build it or pass -OrcaPath.' }
        $OrcaPath = $installed.Source
    }
}
$binary = (Resolve-Path -LiteralPath $OrcaPath).Path
$venv = Join-Path $project '.bili-env'
$runtime = Join-Path $venv 'Scripts/python.exe'
if (!(Test-Path -LiteralPath $runtime)) {
    & $Python -m venv $venv
    if ($LASTEXITCODE) { throw 'Python 3.10+ is required' }
}
& $runtime -I -c "from importlib.metadata import version, distributions; import sys; installed = {d.name.lower() for d in distributions()}; sys.exit(0 if {'bili-agent','typer'} <= installed and version('bili-agent') == '1.4.0' and version('typer') == '0.24.1' else 1)" 2>$null
if ($LASTEXITCODE) {
    $source = Join-Path $project 'bili-cli-main'
    if (!(Test-Path -LiteralPath $source)) { $source = 'bili-agent==1.4.0' }
    & $runtime -m pip install 'typer==0.24.1' $source
    if ($LASTEXITCODE) { throw 'Bili installation failed' }
}
$oldPython = $env:ORCA_BILI_PYTHON
$oldAdapter = $env:ORCA_BILI_ADAPTER
try {
    $env:ORCA_BILI_PYTHON = $runtime
    $env:ORCA_BILI_ADAPTER = Join-Path $PSScriptRoot 'orca-bili.py'
    & $binary serve --open
} finally {
    $env:ORCA_BILI_PYTHON = $oldPython
    $env:ORCA_BILI_ADAPTER = $oldAdapter
}
