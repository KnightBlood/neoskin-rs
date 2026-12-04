# 启动 NeoSkinRS 开发服务器（等价于 `cargo run -- serve`）。
param(
    [switch]$Release
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)

Push-Location $root
try {
    if ($Release) {
        & cargo run --release -- serve
    } else {
        & cargo run -- serve
    }
    exit $LASTEXITCODE
} finally {
    Pop-Location
}
