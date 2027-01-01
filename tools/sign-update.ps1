[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidatePattern('^v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$')][string]$Tag,
    [Parameter(Mandatory)][string]$Assets
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

# Only the version-tag job provides the secret. Never pass it on the command line.
$key = [Security.Cryptography.ECDsa]::Create()
try {
    if ([string]::IsNullOrWhiteSpace($env:DIVECRATE_OTA_PRIVATE_KEY)) { throw 'Missing OTA signing key.' }
    $raw = [Convert]::FromBase64String($env:DIVECRATE_OTA_PRIVATE_KEY.Trim())
    try {
        $read = 0
        $key.ImportPkcs8PrivateKey($raw, [ref]$read)
        if ($read -ne $raw.Length) { throw 'Unexpected signing key data.' }
    } finally { [Array]::Clear($raw, 0, $raw.Length) }
    $trust = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '../desktop-wpf/UpdateTrust.cs')
    $expected = [regex]::Match($trust, 'const string PublicKey = "([^"]+)";').Groups[1].Value
    if ([Convert]::ToBase64String($key.ExportSubjectPublicKeyInfo()) -cne $expected -or
        $key.ExportParameters($false).Curve.Oid.Value -ne '1.2.840.10045.3.1.7') {
        throw 'Signing key does not match the application trust key.'
    }

    $version = $Tag.Substring(1)
    $name = "DiveCrate-$version-win-x64.zip"
    $path = Join-Path (Resolve-Path -LiteralPath $Assets).Path $name
    $zip = [IO.Compression.ZipFile]::Open($path, [IO.Compression.ZipArchiveMode]::Update)
    try {
        $files = @('DiveCrate.exe', 'LICENSE', 'THIRD-PARTY.txt', '便携版说明.txt')
        if ($zip.Entries.Count -ne $files.Count) { throw 'Unexpected package layout.' }
        foreach ($file in $files) {
            if ($null -eq $zip.GetEntry($file)) { throw "Missing $file." }
        }
        $exe = $zip.GetEntry('DiveCrate.exe')
        $size = $exe.Length
        if ($size -le 0 -or $size -gt 64MB) { throw 'Invalid executable size.' }
        $stream = $exe.Open()
        try { $hash = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($stream)) }
        finally { $stream.Dispose() }

        $manifest = [ordered]@{
            schema = 1
            product = 'DiveCrate'
            platform = 'win-x64'
            version = $version
            bytes = $size
            sha256 = $hash
        }
        $content = [Text.Encoding]::UTF8.GetBytes(($manifest | ConvertTo-Json -Compress))
        $algorithm = [Security.Cryptography.HashAlgorithmName]::SHA256
        $format = [Security.Cryptography.DSASignatureFormat]::IeeeP1363FixedFieldConcatenation
        $signature = $key.SignData($content, $algorithm, $format)
        if (!$key.VerifyData($content, $signature, $algorithm, $format)) { throw 'Signature self-check failed.' }
        $entries = @{
            'update.json' = $content
            'update.sig' = [Text.Encoding]::ASCII.GetBytes([Convert]::ToBase64String($signature))
        }
        foreach ($entry in $entries.GetEnumerator()) {
            $stream = $zip.CreateEntry($entry.Key).Open()
            try { $stream.Write($entry.Value, 0, $entry.Value.Length) }
            finally { $stream.Dispose() }
        }
    } finally { $zip.Dispose() }
    if ((Get-Item -LiteralPath $path).Length -gt 64MB) { throw 'Signed archive exceeds the OTA limit.' }
    $digest = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
    [IO.File]::WriteAllText("$path.sha256", "$digest  $name" + [char]10, [Text.Encoding]::ASCII)
} finally { $key.Dispose() }
