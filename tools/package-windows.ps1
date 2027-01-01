param(
    [Parameter(Mandatory)][string]$Source,
    [Parameter(Mandatory)][string]$Tag,
    [Parameter(Mandatory)][string]$Commit,
    [Parameter(Mandatory)][string]$OutputDirectory,
    [Parameter(Mandatory)][string]$VerificationDirectory
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
if ($Tag -cnotmatch '^v\d+\.\d+\.\d+$' -or $Commit -cnotmatch '^[0-9a-f]{40}$') {
    throw 'Expected a formal release tag and an application commit.'
}

# Keep the package smoke test on a hosted runner's separate non-C directory.
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or -not $env:DIVECRATE_TEST_ROOT) {
    throw 'The Windows smoke test requires an isolated GitHub-hosted runner directory.'
}

$Source = (Resolve-Path -LiteralPath $Source).ProviderPath
$desktop = Join-Path $Source 'desktop-wpf'
$desktopProject = Join-Path $desktop 'DiveCrate.csproj'
$hostProject = Join-Path $Source 'desktop-host'
$stage = Join-Path $env:RUNNER_TEMP ('divecrate-publish-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $VerificationDirectory -Force | Out-Null

if ((git -C $Source rev-parse HEAD) -cne $Commit -or (git -C $Source rev-parse --verify "refs/tags/$Tag^{commit}") -cne $Commit) {
    throw 'The Windows application checkout does not match the resolved tag.'
}
$version = dotnet msbuild $desktopProject -getProperty:Version
$manifest = Join-Path $hostProject 'Cargo.toml'
$metadata = cargo +$env:RUST_VERSION metadata --locked --no-deps --format-version 1 --manifest-path $manifest | ConvertFrom-Json
$hostVersion = ($metadata.packages | Where-Object name -CEQ 'divecrate-host').version
if ($hostVersion -cne $version) { throw "Desktop version $version differs from host $hostVersion." }
if ("v$version" -cne $Tag) {
    throw "Tag $Tag does not match the WPF project version $version."
}
Set-Content -LiteralPath (Join-Path $VerificationDirectory 'source-commit.txt') -Value $Commit

Push-Location -LiteralPath $hostProject
try {
    cargo +$env:RUST_VERSION build --release --locked --target x86_64-pc-windows-msvc
    cargo +$env:RUST_VERSION tree --locked --target x86_64-pc-windows-msvc --prefix none --edges normal,build --format '{p}' |
        Set-Content -LiteralPath (Join-Path $VerificationDirectory 'cargo-tree.txt')
} finally {
    Pop-Location
}

$hostPath = Join-Path $hostProject 'target/x86_64-pc-windows-msvc/release/divecrate-host.exe'
dotnet restore $desktopProject --locked-mode
dotnet publish $desktopProject -c Release --runtime win-x64 --self-contained false --no-restore --output $stage "-p:HostPath=$hostPath"
dotnet list $desktopProject package --include-transitive --no-restore |
    Set-Content -LiteralPath (Join-Path $VerificationDirectory 'dotnet-packages.txt')

$application = Join-Path $stage 'DiveCrate.exe'
$productVersion = (Get-Item -LiteralPath $application).VersionInfo.ProductVersion
if (($productVersion -split '\+', 2)[0] -cne $version) {
    throw "The packaged application reports version $productVersion. Expected $version."
}
$published = @(Get-ChildItem -LiteralPath $stage -Force)
if ($published.Count -ne 1 -or $published[0].Name -cne 'DiveCrate.exe' -or $published[0].PSIsContainer) {
    throw 'Expected one WPF application executable before adding notices.'
}
$hostDigest = (Get-FileHash -LiteralPath $hostPath).Hash

$project = Split-Path -Parent $PSScriptRoot
$inputs = @((Join-Path $Source 'LICENSE'), (Join-Path $Source 'docs/THIRD-PARTY.txt'),
    (Join-Path $project 'docs/便携版说明.txt'))
foreach ($file in $inputs) {
    Copy-Item -LiteralPath $file -Destination $stage
}

$entries = [Collections.Generic.Dictionary[string, string]]::new([StringComparer]::Ordinal)
foreach ($entry in (Get-ChildItem -LiteralPath $stage -Recurse -Force)) {
    if ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw "Unexpected link in the Windows publish output: $($entry.FullName)"
    }
    $relativePath = [IO.Path]::GetRelativePath($stage, $entry.FullName)
    $value = if ($entry.PSIsContainer) { 'directory' } else { (Get-FileHash -LiteralPath $entry.FullName).Hash }
    $entries.Add($relativePath, $value)
}

New-Item -ItemType Directory -Path $OutputDirectory | Out-Null
$name = "DiveCrate-$version-win-x64.zip"
$zip = Join-Path $OutputDirectory $name
[IO.Compression.ZipFile]::CreateFromDirectory($stage, $zip)

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;

public static class DiveCrateSmokeWindow
{
    [StructLayout(LayoutKind.Sequential)]
    private struct Rect
    {
        public int Left, Top, Right, Bottom;
    }

    private delegate bool EnumWindowsCallback(IntPtr window, IntPtr parameter);

    [DllImport("user32.dll")]
    private static extern bool EnumWindows(EnumWindowsCallback callback, IntPtr parameter);

    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(IntPtr window, out uint processId);

    [DllImport("user32.dll")]
    private static extern bool IsWindowVisible(IntPtr window);

    [DllImport("user32.dll")]
    private static extern IntPtr GetWindow(IntPtr window, uint command);

    [DllImport("user32.dll")]
    private static extern bool GetClientRect(IntPtr window, out Rect rect);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern int GetWindowTextW(IntPtr window, StringBuilder title, int capacity);

    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool PostMessageW(IntPtr window, uint message, IntPtr wParam, IntPtr lParam);

    private static bool Matches(IntPtr window, uint expectedProcessId, string expectedTitle)
    {
        const uint GW_OWNER = 4;
        if (GetWindowThreadProcessId(window, out uint processId) == 0 || processId != expectedProcessId ||
            !IsWindowVisible(window) || GetWindow(window, GW_OWNER) != IntPtr.Zero ||
            !GetClientRect(window, out Rect rect) || rect.Right <= rect.Left || rect.Bottom <= rect.Top)
            return false;

        var title = new StringBuilder(expectedTitle.Length + 2);
        return GetWindowTextW(window, title, title.Capacity) == expectedTitle.Length &&
            String.Equals(title.ToString(), expectedTitle, StringComparison.Ordinal);
    }

    public static IntPtr Find(uint processId, string title)
    {
        IntPtr match = IntPtr.Zero;
        bool ambiguous = false;
        EnumWindows((window, _) => {
            if (!Matches(window, processId, title))
                return true;
            if (match != IntPtr.Zero)
            {
                ambiguous = true;
                return false;
            }
            match = window;
            return true;
        }, IntPtr.Zero);
        return ambiguous ? IntPtr.Zero : match;
    }

    public static bool TryClose(IntPtr window, uint processId, string title, out int error)
    {
        const uint WM_CLOSE = 0x0010;
        const int ERROR_INVALID_WINDOW_HANDLE = 1400;
        if (!Matches(window, processId, title))
        {
            error = ERROR_INVALID_WINDOW_HANDLE;
            return false;
        }
        bool posted = PostMessageW(window, WM_CLOSE, IntPtr.Zero, IntPtr.Zero);
        error = posted ? 0 : Marshal.GetLastWin32Error();
        return posted;
    }
}
'@


$probe = Join-Path $env:DIVECRATE_TEST_ROOT ('smoke-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $probe | Out-Null
$process = $null
try {
    [IO.Compression.ZipFile]::ExtractToDirectory($zip, $probe)
    $extracted = @(Get-ChildItem -LiteralPath $probe -Recurse -Force)
    if ($extracted.Count -ne $entries.Count) {
        throw 'Unexpected number of entries in the Windows portable ZIP.'
    }
    foreach ($entry in $extracted) {
        $relativePath = [IO.Path]::GetRelativePath($probe, $entry.FullName)
        $value = if ($entry.PSIsContainer) { 'directory' } else { (Get-FileHash -LiteralPath $entry.FullName).Hash }
        if (-not $entries.ContainsKey($relativePath) -or $value -cne $entries[$relativePath]) {
            throw "Unexpected or modified Windows portable ZIP entry: $relativePath"
        }
    }

    $portable = Join-Path $probe 'DiveCrate.exe'
    $windowTitle = 'DiveCrate · 潜兵整备箱'
    $database = Join-Path $probe 'Data/Library/DiveCrate.sqlite3'
    $process = Start-Process -FilePath $portable -WorkingDirectory $probe -PassThru
    $deadline = [Diagnostics.Stopwatch]::StartNew()
    do {
        Start-Sleep -Milliseconds 200
        $process.Refresh()
        if ($process.HasExited) {
            throw "DiveCrate exited during startup (elapsed=$($deadline.ElapsedMilliseconds)ms, exitCode=$($process.ExitCode))."
        }
        try { $image = $process.Path } catch { $image = $null }
        $window = [DiveCrateSmokeWindow]::Find([uint32]$process.Id, $windowTitle)
        $library = Get-Item -LiteralPath $database -ErrorAction SilentlyContinue
        $libraryBytes = if ($library) { $library.Length } else { 0 }
        $imageMatches = $image -ieq $portable
        $ready = $window -ne [IntPtr]::Zero -and $imageMatches -and $libraryBytes -gt 0
    } until ($ready -or $deadline.Elapsed.TotalSeconds -ge 30)
    $startup = "Windows startup: pid=$($process.Id), elapsed=$($deadline.ElapsedMilliseconds)ms, hwnd=$window, imageMatches=$imageMatches, libraryBytes=$libraryBytes."
    Write-Host $startup
    Set-Content -LiteralPath (Join-Path $VerificationDirectory 'windows-smoke.txt') -Value $startup
    if (-not $ready) { throw 'The isolated Windows package did not open and create a non-empty library.' }

    $controller = Join-Path $probe "Data/Runtime/DiveCrate.Core-$hostDigest.exe"
    $hostFile = Get-Item -LiteralPath $controller
    if (($hostFile.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        (Get-FileHash -LiteralPath $controller).Hash -cne $hostDigest) {
        throw 'Installed Rust host differs from the controller compiled for this package.'
    }
    "Rust host verified: $hostDigest" | Add-Content -LiteralPath (Join-Path $VerificationDirectory 'windows-smoke.txt')

    $deadline.Restart()
    $closeSent = $false
    $closeAttempts = 0
    $lastCloseResult = 'not attempted'
    $lastCloseWindow = [IntPtr]::Zero
    do {
        $process.Refresh()
        if ($process.HasExited) { break }
        try { $image = $process.Path } catch { $image = $null }
        $window = [DiveCrateSmokeWindow]::Find([uint32]$process.Id, $windowTitle)
        if ($image -ieq $portable -and $window -ne [IntPtr]::Zero) {
            $lastCloseWindow = $window
            $closeAttempts++
            $closeError = 0
            if ([DiveCrateSmokeWindow]::TryClose($window, [uint32]$process.Id, $windowTitle, [ref]$closeError)) {
                $closeSent = $true
                $lastCloseResult = 'posted'
            } else {
                $lastCloseResult = "Win32 error $closeError"
            }
        }
        if ($process.WaitForExit(500)) { break }
    } until ($deadline.Elapsed.TotalSeconds -ge 15)

    $exited = $process.HasExited
    $exitCode = if ($exited) { $process.ExitCode } else { 'still running' }
    $library = Get-Item -LiteralPath $database -ErrorAction SilentlyContinue
    $libraryBytes = if ($library) { $library.Length } else { 0 }
    $shutdown = "Windows shutdown: elapsed=$($deadline.ElapsedMilliseconds)ms, hwnd=$lastCloseWindow, attempts=$closeAttempts, posted=$closeSent, lastResult=$lastCloseResult, exited=$exited, exitCode=$exitCode, libraryBytes=$libraryBytes."
    Write-Host $shutdown
    Add-Content -LiteralPath (Join-Path $VerificationDirectory 'windows-smoke.txt') -Value $shutdown
    if (-not $closeSent -or -not $exited -or $exitCode -ne 0 -or $libraryBytes -eq 0) {
        throw 'The isolated Windows package did not exit cleanly after the window close request.'
    }

} finally {
    if ($process -and -not $process.HasExited) {
        Stop-Process -InputObject $process -ErrorAction SilentlyContinue
        $process.WaitForExit(5000) | Out-Null
    }
    # The disposable runner reclaims the isolated extraction directory.
}

$digest = (Get-FileHash -LiteralPath $zip).Hash.ToLowerInvariant()
"$digest  $name" | Set-Content -LiteralPath "$zip.sha256" -Encoding ascii
