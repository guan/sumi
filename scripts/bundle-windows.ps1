# Builds target/Sumi-<version>-windows-x64.zip and its checksum for a release.
$ErrorActionPreference = "Stop"
Set-Location "$PSScriptRoot/.."

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.*)"').Matches[0].Groups[1].Value
cargo build --release --locked
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$folder = "target/Sumi"
Remove-Item $folder -Recurse -Force -ErrorAction SilentlyContinue
New-Item $folder -ItemType Directory | Out-Null
Copy-Item target/release/sumi.exe "$folder/Sumi.exe"
Copy-Item LICENSE "$folder/LICENSE.txt"
python scripts/third-party-licenses.py x86_64-pc-windows-msvc "$folder/THIRD-PARTY-LICENSES.txt"
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$zip = "target/Sumi-$version-windows-x64.zip"
Compress-Archive -Path $folder -DestinationPath $zip -Force
# Sumi checks a download against this before installing it as an update.
(Get-FileHash $zip -Algorithm SHA256).Hash.ToLower() | Set-Content -NoNewline -Encoding ascii "$zip.sha256"
Write-Output $zip
