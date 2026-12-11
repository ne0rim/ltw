<#
.SYNOPSIS
    Downloads the Poly Haven models and textures the map's art is built from.

.DESCRIPTION
    Saves them in art-source\polyhaven (about 170 MB, 71 files; not kept in
    git, because this script can always fetch them again). Every file is
    checked against Poly Haven's checksum, and files already there are
    skipped, so it is safe to run again if it stops part way.

    Everything on Poly Haven is CC0 (public domain): https://polyhaven.com/license

.EXAMPLE
    .\art-source\scripts\get-polyhaven.ps1
#>
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'   # the progress bar makes downloads very slow
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

# Models: 1K textures, glTF.
$models = 'fir_sapling_medium', 'fern_02', 'grass_medium_01', 'shrub_04',
    'rock_moss_set_01', 'rock_moss_set_02', 'boulder_01', 'dead_tree_trunk',
    'tree_stump_01', 'dry_branches_medium_01'
# Ground, rock and bark: 2K colour, normal and ARM (occlusion, roughness, metal).
$textures = 'forrest_ground_01', 'forest_leaves_04', 'leafy_grass',
    'forest_ground_04', 'mossy_rock', 'pine_bark'
$maps = 'Diffuse', 'nor_gl', 'arm'

$root = Join-Path (Split-Path $PSScriptRoot -Parent) 'polyhaven'
$agent = 'lead-the-way-asset-script'
$script:got = 0; $script:had = 0; $script:bad = @()

function Get-Info($id) {
    Invoke-RestMethod -UseBasicParsing -UserAgent $agent "https://api.polyhaven.com/files/$id"
}

function Save-File($entry, $path) {
    if (([uri]$entry.url).Host -ne 'dl.polyhaven.org' -or $path -match '\.\.') {
        $script:bad += "$path (unexpected address)"; return
    }
    if ((Test-Path $path) -and (Get-FileHash $path -Algorithm MD5).Hash -eq $entry.md5) {
        $script:had++; return
    }
    New-Item -ItemType Directory -Force (Split-Path $path -Parent) | Out-Null
    Write-Host ("  {0} ({1:N1} MB)" -f (Split-Path $path -Leaf), ($entry.size / 1MB))
    try {
        Invoke-WebRequest -UseBasicParsing -UserAgent $agent $entry.url -OutFile $path
    } catch {
        $script:bad += "$path ($($_.Exception.Message))"; return
    }
    if ((Get-FileHash $path -Algorithm MD5).Hash -eq $entry.md5) { $script:got++ }
    else { Remove-Item $path; $script:bad += "$path (checksum didn't match)" }
}

foreach ($id in $models) {
    Write-Host $id -ForegroundColor Cyan
    $gltf = (Get-Info $id).gltf.'1k'.gltf
    $dir = Join-Path $root "models\$id"
    Save-File $gltf (Join-Path $dir "$id.gltf")
    foreach ($f in $gltf.include.PSObject.Properties) {
        Save-File $f.Value (Join-Path $dir $f.Name.Replace('/', '\'))
    }
}
foreach ($id in $textures) {
    Write-Host $id -ForegroundColor Cyan
    $info = Get-Info $id
    foreach ($m in $maps) {
        $f = $info.$m.'2k'.jpg
        Save-File $f (Join-Path $root "textures\$id\$(Split-Path $f.url -Leaf)")
    }
}

Write-Host "`n$script:got downloaded, $script:had already here, $($script:bad.Count) failed -> $root"
if ($script:bad) {
    $script:bad | ForEach-Object { Write-Host "  $_" -ForegroundColor Red }
    Write-Host "Run this again to retry."
    exit 1
}
