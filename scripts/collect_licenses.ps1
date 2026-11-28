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
    $missing = @()
    $selectionRows = @("name`tversion`tselected_license`tupstream_repository`tupstream_commit`tfile`tsha256")
    $evidenceRoot = Join-Path $PSScriptRoot 'license-evidence'
    $evidenceManifest = @(Get-Content -LiteralPath (Join-Path $evidenceRoot 'manifest.json') -Raw | ConvertFrom-Json)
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
        $reviewedChoice = $false
        $evidence = @($evidenceManifest | Where-Object { $_.name -eq $pkg.name -and $_.version -eq $pkg.version })
        if ($evidence.Count -gt 1) { throw "Duplicate license evidence for $($pkg.name) $($pkg.version)" }
        if ($evidence.Count -eq 1) {
            $item = $evidence[0]
            if ($expression -cne [string]$item.declared_license) { throw "License metadata changed for $($pkg.name) $($pkg.version)" }
            $vcsPath = Join-Path $pkgRoot '.cargo_vcs_info.json'
            $vcs = Get-Content -LiteralPath $vcsPath -Raw | ConvertFrom-Json
            if ([string]$vcs.git.sha1 -cne [string]$item.commit) { throw "Upstream revision mismatch for $($pkg.name) $($pkg.version)" }
            $evidencePath = Join-Path (Join-Path $evidenceRoot ($pkg.name + '-' + $pkg.version)) ([string]$item.file)
            $actualHash = (Get-FileHash -LiteralPath $evidencePath -Algorithm SHA256).Hash.ToLowerInvariant()
            if ($actualHash -cne [string]$item.sha256) { throw "License evidence checksum mismatch for $($pkg.name) $($pkg.version)" }
            $relativeEvidence = 'UPSTREAM-' + [string]$item.file
            Copy-Item -LiteralPath $evidencePath -Destination (Join-Path $pkgDir $relativeEvidence) -Force
            $copied += $relativeEvidence
            $selectionRows += (@($pkg.name,$pkg.version,$item.selected_license,$item.repository,$item.commit,$relativeEvidence,$actualHash) -join "`t")
            if ($pkg.name -eq 'r-efi' -and $item.selected_license -ceq 'MIT') { $reviewedChoice = $true }
        }
        if (-not $expression) { $review += "$($pkg.name) $($pkg.version): no SPDX expression; inspect license files" }
        if (-not $copied.Count) {
            $missing += "$($pkg.name) $($pkg.version)"
            $review += "$($pkg.name) $($pkg.version): no license/notice files collected"
        }
        if (-not $reviewedChoice -and $expression -match 'GPL|LGPL|MPL|EPL|CDDL|SSPL|LicenseRef|BUSL') {
            $review += "$($pkg.name) $($pkg.version): review license choices and obligations ($expression)"
        }
        $rows += (@($pkg.name,$pkg.version,$expression,($copied -join ';'),$pkg.source) -join "`t")
    }
    $selectionRows | Set-Content -LiteralPath (Join-Path $cargoDir 'LICENSE_SELECTIONS.tsv') -Encoding UTF8
    $review += 'Native WebView2 SDK/loader: separate Microsoft redistribution terms and notices must be verified before public release.'
    $rows | Set-Content -LiteralPath (Join-Path $cargoDir 'DEPENDENCIES.tsv') -Encoding UTF8
    @('Manual review is required before public distribution. This list is not a legal clearance.', 'Inspect every dependency license and all bundled third-party components, including notices not collected by filename.') + $review | Set-Content -LiteralPath (Join-Path $cargoDir 'REVIEW_REQUIRED.txt') -Encoding UTF8
    $xtermDir = Join-Path $Destination 'xterm'
    New-Item -ItemType Directory -Path $xtermDir -Force | Out-Null
    Copy-Item -LiteralPath (Join-Path $root 'crates/peartolauncher/src/terminal_web/LICENSE-xterm.txt') -Destination $xtermDir
    if ($missing.Count) { throw ('Missing dependency license files: ' + ($missing -join '; ')) }
    if ($review.Count) { Write-Warning "Dependency license inventory flags $($review.Count) items for manual review." }
} finally { Pop-Location }
