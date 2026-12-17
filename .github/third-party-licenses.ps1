# Writes the licence text of every crate that is compiled into the exe.
param([Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'

$names = cargo tree --locked --edges 'normal,no-proc-macro' --prefix none --format '{p}' |
    ForEach-Object { ($_ -split ' ')[0] } | Sort-Object -Unique | Where-Object { $_ -ne 'night_light' }
$packages = (cargo metadata --locked --format-version 1 | ConvertFrom-Json).packages |
    Where-Object { $names -contains $_.name }
if (-not $packages) { throw 'no crates found' }

$parts = foreach ($p in $packages | Sort-Object name) {
    $folder = Split-Path $p.manifest_path
    $file = Get-ChildItem $folder -File | Where-Object { $_.Name -match '^licen[cs]e(-mit)?(\.\w+)?$' } |
        Sort-Object { $_.Name -notmatch 'mit' } | Select-Object -First 1
    if (-not $file) { throw "no licence file in $($p.name) $($p.version)" }
    "==== $($p.name) $($p.version) ($($p.license)) ====`n`n$([IO.File]::ReadAllText($file.FullName).Trim())`n"
}
[IO.File]::WriteAllText($Out, "night_light.exe includes these Rust crates.`n`n" + ($parts -join "`n"))
"$(@($packages).Count) crates written to $Out"
