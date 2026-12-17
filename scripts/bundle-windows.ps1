# Builds target/sumi-<version>-windows-x64.zip for a release.
$ErrorActionPreference = "Stop"
Set-Location "$PSScriptRoot/.."

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.*)"').Matches[0].Groups[1].Value
cargo build --release --locked
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$zip = "target/sumi-$version-windows-x64.zip"
Compress-Archive -Path target/release/sumi.exe -DestinationPath $zip -Force
Write-Output $zip
