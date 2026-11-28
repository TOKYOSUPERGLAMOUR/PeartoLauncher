# Collect upstream license files and a conservative inventory of all resolved crates.
param([Parameter(Mandatory=$true)][string]$Destination)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Push-Location $root
try {
    $raw = & cargo metadata --locked --format-version 1
    if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed.' }
    $metadata = ($raw -join "`n") | ConvertFrom-Json
    $cargoDir = Join-Path $Destination 'cargo'
    New-Item -ItemType Directory -Path $cargoDir -Force | Out-Null
    $rows = @("name`tversion`tlicense_expression`tlicense_files`tsource")
    $review = @()
    foreach ($pkg in ($metadata.packages | Sort-Object name,version)) {
        if (-not $pkg.source) { continue }
        $pkgRoot = Split-Path -Parent $pkg.manifest_path
        $pkgDir = Join-Path $cargoDir ($pkg.name + '-' + $pkg.version)
        New-Item -ItemType Directory -Path $pkgDir -Force | Out-Null
        $prefix = [IO.Path]::GetFullPath($pkgRoot).TrimEnd([char[]]@('\','/')) + [IO.Path]::DirectorySeparatorChar
        $files = @(Get-ChildItem -LiteralPath $pkgRoot -File -Force | Where-Object { $_.Name -match '^(LICENSE|LICENCE|COPYING|COPYRIGHT|NOTICE|UNLICENSE)([._-]|$)' })
        $licenseFolder = Join-Path $pkgRoot 'LICENSES'
        if (Test-Path -LiteralPath $licenseFolder -PathType Container) {
            $files += @(Get-ChildItem -LiteralPath $licenseFolder -File -Recurse)
        }
        if ($pkg.license_file) {
            $declared = [string]$pkg.license_file
            if (-not [IO.Path]::IsPathRooted($declared)) { $declared = Join-Path $pkgRoot $declared }
            if (Test-Path -LiteralPath $declared -PathType Leaf) { $files += Get-Item -LiteralPath $declared }
            else { $review += "$($pkg.name) $($pkg.version): declared license file missing" }
        }
        $copied = @()
        foreach ($file in ($files | Sort-Object FullName -Unique)) {
            $full = [IO.Path]::GetFullPath($file.FullName)
            if (-not $full.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) {
                $review += "$($pkg.name) $($pkg.version): license path outside crate"
                continue
            }
            $relative = $full.Substring($prefix.Length)
            $dest = Join-Path $pkgDir $relative
            New-Item -ItemType Directory -Path (Split-Path -Parent $dest) -Force | Out-Null
            Copy-Item -LiteralPath $full -Destination $dest -Force
            $copied += $relative.Replace('\','/')
        }
        $expression = [string]$pkg.license
        if (-not $expression) { $review += "$($pkg.name) $($pkg.version): no SPDX expression; inspect license files" }
        if (-not $copied.Count) { $review += "$($pkg.name) $($pkg.version): no license/notice files collected" }
        if ($expression -match 'GPL|LGPL|MPL|EPL|CDDL|SSPL|LicenseRef|BUSL') {
            $review += "$($pkg.name) $($pkg.version): review license choices and obligations ($expression)"
        }
        $rows += (@($pkg.name,$pkg.version,$expression,($copied -join ';'),$pkg.source) -join "`t")
    }
    $rows | Set-Content -LiteralPath (Join-Path $cargoDir 'DEPENDENCIES.tsv') -Encoding UTF8
    @('Manual review is required before public distribution. This list is not a legal clearance.', 'Inspect every dependency license and all bundled third-party components, including notices not collected by filename.') + $review | Set-Content -LiteralPath (Join-Path $cargoDir 'REVIEW_REQUIRED.txt') -Encoding UTF8
    $xtermDir = Join-Path $Destination 'xterm'
    New-Item -ItemType Directory -Path $xtermDir -Force | Out-Null
    Copy-Item -LiteralPath (Join-Path $root 'crates/peartolauncher/src/terminal_web/LICENSE-xterm.txt') -Destination $xtermDir
    if ($review.Count) { Write-Warning "Dependency license inventory flags $($review.Count) items for manual review." }
} finally { Pop-Location }
