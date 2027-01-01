$ErrorActionPreference = 'Stop'

$testParent = $env:RUNNER_TEMP
if ([IO.Path]::GetPathRoot($testParent) -eq 'C:\') {
    $testParent = 'D:\'
}
if (-not (Test-Path -LiteralPath $testParent -PathType Container)) {
    throw 'DiveCrate needs a writable local drive other than C:.'
}
$testRoot = Join-Path $testParent "divecrate-tests-$env:GITHUB_RUN_ID-$env:GITHUB_RUN_ATTEMPT"
New-Item -ItemType Directory -Path $testRoot -Force | Out-Null
"DIVECRATE_TEST_ROOT=$testRoot" >> $env:GITHUB_ENV
