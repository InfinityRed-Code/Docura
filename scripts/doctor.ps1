# Verify toolchain + pdfium are present on Windows (`mise run doctor`).
$res = 'apps/desktop-tauri/src-tauri/resources/pdfium.dll'
Write-Host "== toolchain =="
cargo --version; rustc --version; node --version; pnpm --version
Write-Host "== pdfium =="
if (Test-Path vendor/pdfium/pdfium.dll) { Write-Host "ok: vendor/pdfium/pdfium.dll" } else { Write-Host "MISSING: vendor/pdfium/pdfium.dll"; exit 1 }
if (Test-Path $res) { Write-Host "ok: $res" } else { Write-Host "MISSING (run: mise run pdfium): $res" }
Write-Host "== tesseract (installer only) =="
if (Test-Path vendor/tesseract/tesseract.exe) { Write-Host "ok: vendor/tesseract" } else { Write-Host "MISSING (run: mise run tesseract): vendor/tesseract" }
