# 构建 NeoSkinRS。
# TLS 走 rustls，不需要 OpenSSL、Perl 或 NASM。
param(
    [switch]$Release
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)

Push-Location $root
try {
    if ($Release) {
        & cargo build --release
    } else {
        & cargo build
    }
    exit $LASTEXITCODE
} finally {
    Pop-Location
}
