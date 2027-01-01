using System.Diagnostics;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

namespace DiveCrate;

internal static class UpdateTransaction
{
    const string Apply = "--apply-update";
    const string Recover = "--recover-update";
    const string Trial = "--updated";
    const string Worker = "Updater.exe";

    static string Root => Path.TrimEndingDirectorySeparator(Path.GetFullPath(AppContext.BaseDirectory));
    static string Updates(string root) => Path.Combine(root, "Data", "Updates");
    static string Marker(string root) => Path.Combine(Updates(root), "active.json");
    static string Pending(string root) => Path.Combine(Updates(root), "pending.zip");
    static string Target(string root) => Path.Combine(root, UpdatePackage.Executable);

    static readonly string CurrentVersion =
        (typeof(UpdateTransaction).Assembly.GetCustomAttribute<AssemblyInformationalVersionAttribute>()
            ?.InformationalVersion ?? "").Split('+')[0];

    static FileStream? session;
    static Job? trial;
    static string? notice;
    internal static bool IsStartupProbe => trial is not null;
    internal static string? Notice() => notice;

    sealed record Job(string Id, int ParentPid, long ParentStarted, string BeforeVersion, string BeforeHash,
        string Version, string AfterHash, string PackageHash);

    sealed record Outcome(string Id, string Result, long Finished);

    static string Attempt(string root, Job job) => Path.Combine(Updates(root), job.Id);
    static string Member(string root, Job job, string name) => Path.Combine(Attempt(root, job), name);

    internal static int? Enter(string[] args)
    {
        bool helper = args.Length > 0 && args[0] is Apply or Recover;
        try
        {
            if (helper)
            {
                if (args.Length is not (2 or 4) || !IsId(args[1]) ||
                    (args[0] == Apply && args.Length != 2) || (args[0] == Recover && args.Length != 4))
                    throw new InvalidDataException("更新启动参数无效。");
                return RunWorker(RootFromWorker(args[1]), args);
            }

            string root = Root;
            DirectoryReady(Updates(root));
            session = OpenSession(root);
            if (args.Length > 0 && args[0] == Trial)
            {
                if (args.Length != 2 || !IsId(args[1]))
                    throw new InvalidDataException("更新启动参数无效。");
                var job = ReadJob(root);
                if (job.Id != args[1] || job.Version != CurrentVersion ||
                    !IsThisProcess(Target(root)) || !Matches(Target(root), job.AfterHash))
                    throw new InvalidDataException("无法确认新版本启动。");
                // Only a live updater may start a trial. An interrupted transaction enters recovery.
                if (TryAcquire(root) is { } idle)
                {
                    idle.Dispose();
                    throw new IOException("更新已中断，请重新打开 DiveCrate 以恢复。");
                }
                trial = job;
                return null;
            }

            if (Exists(Marker(root)))
            {
                using var operation = TryAcquire(root);
                if (operation is null)
                    throw new IOException("DiveCrate 正在安装更新，请等待安装结束。");
                Job job = ReadJob(root);
                using var current = Process.GetCurrentProcess();
                StartWorker(root, job, Recover, current);
                session.Dispose();
                session = null;
                return 0;
            }

            using (var operation = TryAcquire(root))
            {
                if (operation is not null && !Exists(Marker(root))) Cleanup(root);
            }
            return null;
        }
        catch (Exception error)
        {
            session?.Dispose();
            session = null;
            MessageBox.Show(error.Message, "DiveCrate 更新", MessageBoxButton.OK, MessageBoxImage.Warning);
            return 1;
        }
    }

    internal static string Stage(string zipPath, string? expectedVersion)
    {
        string root = Root;
        RequireMain(root);
        using var operation = Acquire(root);
        EnsureIdle(root);
        string zip = Temporary(root, ".zip");
        string candidate = Temporary(root, ".exe");
        CopyNew(zipPath, zip);
        try
        {
            var manifest = UpdatePackage.VerifyAndExtract(zip, candidate, UpdateTrust.PublicKey,
                UpdatePackage.ParseVersion(CurrentVersion), expectedVersion);
            File.Delete(candidate);
            string pending = Pending(root);
            bool replace = Exists(pending);
            if (replace)
            {
                try { _ = VerifyPending(root, minimum: new Version(0, 0, 0)); }
                catch (Exception error) when (IsPackageError(error))
                {
                    throw new IOException("暂存目录已有无法验证的 pending.zip。请先将这个文件移到其他位置。", error);
                }
            }
            File.Move(zip, pending, overwrite: replace);
            return manifest.Version;
        }
        finally { DeleteIfPresent(zip); }
    }

    internal static string? PendingVersion()
    {
        string root = Root;
        if (!IsThisProcess(Target(root)) || !Exists(Pending(root))) return null;
        using var operation = TryAcquire(root);
        if (operation is null || Exists(Marker(root)) || !Exists(Pending(root))) return null;
        try { return VerifyPending(root, UpdatePackage.ParseVersion(CurrentVersion)).Version; }
        catch (Exception error) when (IsPackageError(error)) { return null; }
    }

    internal static void DiscardPending(string expectedVersion)
    {
        string root = Root;
        RequireMain(root);
        using var operation = Acquire(root);
        EnsureIdle(root);
        string path = Pending(root);
        if (!Exists(path)) return;
        _ = VerifyPending(root, new Version(0, 0, 0), expectedVersion);
        File.Delete(path);
    }

    static UpdatePackage.Manifest VerifyPending(string root, Version minimum, string? expectedVersion = null)
    {
        string candidate = Temporary(root, ".exe");
        var manifest = UpdatePackage.VerifyAndExtract(Pending(root), candidate, UpdateTrust.PublicKey,
            minimum, expectedVersion);
        File.Delete(candidate);
        return manifest;
    }

    static bool IsPackageError(Exception error) => error is IOException or InvalidDataException or JsonException
        or FormatException or InvalidOperationException or UnauthorizedAccessException
        or System.Security.Cryptography.CryptographicException;

    internal static void StartApply(string? expectedVersion = null)
    {
        string root = Root;
        RequireMain(root);
        using var operation = Acquire(root);
        EnsureIdle(root);
        string staged = Temporary(root, ".zip");
        CopyNew(Pending(root), staged, UpdatePackage.MaxZip);
        try
        {
            string candidate = Temporary(root, ".exe");
            var manifest = UpdatePackage.VerifyAndExtract(staged, candidate, UpdateTrust.PublicKey,
                UpdatePackage.ParseVersion(CurrentVersion), expectedVersion);
            File.Delete(candidate);
            PrepareAttempt(root, staged, manifest);
        }
        finally { DeleteIfPresent(staged); }
    }

    static void PrepareAttempt(string root, string staged, UpdatePackage.Manifest manifest)
    {
        using var parent = Process.GetCurrentProcess();
        string id = Guid.NewGuid().ToString("N");
        string directory = Path.Combine(Updates(root), id);
        if (Exists(directory)) throw new IOException("更新目录已存在，请重试。");
        DirectoryReady(directory);
        string zip = Path.Combine(directory, "package.zip");
        string worker = Path.Combine(directory, Worker);
        string receipt = Path.Combine(directory, "receipt");
        var generated = new List<string>();
        try
        {
            File.Move(staged, zip);
            generated.Add(zip);
            CopyNew(Target(root), worker, UpdatePackage.MaxZip);
            generated.Add(worker);
            var job = new Job(id, parent.Id, Started(parent), CurrentVersion, UpdatePackage.FileHash(worker),
                manifest.Version, manifest.Sha256.ToUpperInvariant(), UpdatePackage.FileHash(zip));
            using (var verified = OpenMatch(Target(root), job.BeforeHash))
            {
                if (UpdatePackage.ProductVersion(Target(root)) != job.BeforeVersion)
                    throw new InvalidDataException("当前程序的版本与更新信息不符。");
            }
            string record = ProtectText(JsonSerializer.Serialize(job));
            WriteState(root, receipt, record, overwrite: false);
            generated.Add(receipt);
            WriteState(root, Marker(root), record, overwrite: false);
            generated.Add(Marker(root));
            StartWorker(root, job, Apply);
        }
        catch
        {
            foreach (string file in generated.AsEnumerable().Reverse()) DeleteIfPresent(file);
            if (!Directory.EnumerateFileSystemEntries(directory).Any()) Directory.Delete(directory);
            throw;
        }
    }

    internal static bool ConfirmStartup()
    {
        if (trial is not { } job) return false;
        string root = Root;
        if (ReadJob(root) != job || !Matches(Target(root), job.AfterHash))
            throw new InvalidDataException("新版验证失败，无法完成更新。");
        UpdatePackage.EnsureSafePath(Attempt(root, job));
        string acknowledgement = ProtectText(job.Id);
        WriteState(root, Member(root, job, "confirmed"), acknowledgement, overwrite: false);
        try
        {
            string seen = Member(root, job, "seen");
            if (!Exists(seen)) WriteState(root, seen, acknowledgement, overwrite: false);
        }
        catch (Exception error) when (IsPackageError(error)) { }
        trial = null;
        return true;
    }

    static int RunWorker(string root, string[] args)
    {
        string? launchHash = null;
        int exitCode = 0;
        using (var operation = Acquire(root, 250))
        {
            Job job = ReadJob(root);
            bool recover = args[0] == Recover;
            CheckWorker(root, job, args[1], recover);
            int parentId = job.ParentPid;
            long parentStarted = job.ParentStarted;
            if (recover && (!int.TryParse(args[2], out parentId) || !long.TryParse(args[3], out parentStarted)))
                throw new InvalidDataException("更新恢复参数无效。");

            Process? next = null;
            try
            {
                WaitForParent(parentId, parentStarted);
                using (var idle = ExclusiveSession(root))
                {
                    if (recover)
                    {
                        if (IsConfirmed(root, job))
                        {
                            Finish(root, job, "installed");
                            launchHash = job.AfterHash;
                        }
                        else
                        {
                            Restore(root, job);
                            Finish(root, job, "rolled-back");
                            launchHash = job.BeforeHash;
                        }
                    }
                    else
                    {
                        string candidate = Member(root, job, "replacement.exe");
                        var verified = UpdatePackage.VerifyAndExtract(Member(root, job, "package.zip"),
                            candidate, UpdateTrust.PublicKey, UpdatePackage.ParseVersion(job.BeforeVersion), job.Version);
                        if (!verified.Sha256.Equals(job.AfterHash, StringComparison.OrdinalIgnoreCase) ||
                            !Matches(Target(root), job.BeforeHash))
                            throw new InvalidDataException("程序文件已变化，请重新准备更新。");

                        string backup = Member(root, job, "previous.exe");
                        if (Exists(backup)) throw new IOException("更新备份文件已存在。");
                        UpdatePackage.EnsureSafePath(candidate);
                        UpdatePackage.EnsureSafePath(backup);
                        UpdatePackage.EnsureSafePath(Target(root));
                        File.Replace(candidate, Target(root), backup);
                    }
                }
                if (!recover)
                {
                    next = StartMain(root, job.AfterHash, Trial, job.Id);
                    var timer = Stopwatch.StartNew();
                    while (timer.Elapsed < TimeSpan.FromSeconds(90) && !next.HasExited && !IsConfirmed(root, job))
                        Thread.Sleep(160);
                    if (!IsConfirmed(root, job))
                        throw new IOException("新版未能完成初始化。");
                    Finish(root, job, "installed");
                }
            }
            catch (Exception failure)
            {
                // A verified startup is the commit point. A cleanup error must never roll it back.
                if (IsConfirmed(root, job)) throw new IOException("更新已启动，重新打开后将完成收尾。", failure);
                exitCode = 1;
                try
                {
                    if (next is not null && !next.HasExited)
                    {
                        if (!next.CloseMainWindow() || !next.WaitForExit(4000))
                        {
                            next.Kill();
                            if (!next.WaitForExit(6000)) throw new IOException("新版未能退出。");
                        }
                    }
                    using (var idle = ExclusiveSession(root))
                    {
                        Restore(root, job);
                        Finish(root, job, "rolled-back");
                        launchHash = job.BeforeHash;
                    }
                }
                catch (Exception restore)
                {
                    throw new IOException("更新需要恢复。关闭所有 DiveCrate 窗口后重新打开。", new AggregateException(failure, restore));
                }
            }
            finally { next?.Dispose(); }
        }
        if (launchHash is not null) StartMain(root, launchHash).Dispose();
        return exitCode;
    }

    static void Restore(string root, Job job)
    {
        string target = Target(root);
        if (Matches(target, job.BeforeHash)) return;
        bool exists = Exists(target);
        if (exists && !Matches(target, job.AfterHash))
            throw new IOException("主程序内容与更新记录不符，已保留文件供手动恢复。");
        string backup = Member(root, job, "previous.exe");
        using (OpenMatch(backup, job.BeforeHash))
        {
            if (UpdatePackage.ProductVersion(backup) != job.BeforeVersion)
                throw new InvalidDataException("备份程序版本无效。");
        }
        if (exists) File.Replace(backup, target, null);
        else File.Move(backup, target);
        using var proof = OpenMatch(target, job.BeforeHash);
    }

    static bool IsConfirmed(string root, Job job)
    {
        string path = Member(root, job, "confirmed");
        try
        {
            return Exists(path) && UnprotectText(ReadText(path, 4096)) == job.Id &&
                Matches(Target(root), job.AfterHash);
        }
        catch (Exception error) when (IsPackageError(error)) { return false; }
    }

    static void Finish(string root, Job job, string result)
    {
        // Optional bookkeeping must never block a verified installation or rollback.
        try
        {
            string path = Member(root, job, "outcome");
            if (!Exists(path))
                WriteState(root, path, ProtectText(JsonSerializer.Serialize(
                    new Outcome(job.Id, result, DateTime.UtcNow.Ticks))), overwrite: false);
        }
        catch (Exception error) when (IsPackageError(error)) { }

        if (ReadJob(root) != job) throw new IOException("活动更新记录已变化，已保留记录。");
        File.Delete(Marker(root));
        if (result == "installed")
        {
            try { DeleteVerified(Pending(root), job.PackageHash); }
            catch (Exception error) when (IsPackageError(error)) { }
        }
    }

    static Job ReadJob(string root) => ReadReceipt(Marker(root));

    static Job ReadReceipt(string path)
    {
        Job? job = JsonSerializer.Deserialize<Job>(UnprotectText(ReadText(path, 8192)));
        if (job is null || !IsId(job.Id) || job.ParentPid <= 0 || job.ParentStarted <= 0 ||
            !UpdatePackage.IsHash(job.BeforeHash) || !UpdatePackage.IsHash(job.AfterHash) ||
            !UpdatePackage.IsHash(job.PackageHash) ||
            UpdatePackage.ParseVersion(job.Version) < UpdatePackage.ParseVersion(job.BeforeVersion))
            throw new InvalidDataException("更新记录已损坏。");
        return job;
    }

    static bool IsId(string? id) => id is { Length: 32 } && id.All(Uri.IsHexDigit);

    static string RootFromWorker(string id)
    {
        var attempt = new DirectoryInfo(Root);
        if (attempt.Name != id || attempt.Parent is not { Name: "Updates" } updates ||
            updates.Parent is not { Name: "Data" } data || data.Parent is not { } root)
            throw new InvalidDataException("更新程序目录不正确。");
        UpdatePackage.EnsureSafePath(attempt.FullName);
        return root.FullName;
    }

    static void StartWorker(string root, Job job, string mode, Process? parent = null)
    {
        if (parent is null)
        {
            StartProcess(Member(root, job, Worker), root, job.BeforeHash, [mode, job.Id]).Dispose();
            return;
        }

        string source = Target(root);
        if (!IsThisProcess(source))
            throw new InvalidOperationException("请从安装目录打开 DiveCrate 以恢复更新。");
        string digest = UpdatePackage.FileHash(source);
        if (digest != job.BeforeHash && digest != job.AfterHash)
            throw new InvalidDataException("当前运行程序与更新记录不符，无法自动恢复。");
        string recovery = Member(root, job, "Recover-" + Guid.NewGuid().ToString("N") + ".exe");
        CopyNew(source, recovery);
        StartProcess(recovery, root, digest, [mode, job.Id, parent.Id.ToString(), Started(parent).ToString()]).Dispose();
    }

    static void CheckWorker(string root, Job job, string id, bool recover)
    {
        string self = Environment.ProcessPath ?? throw new InvalidOperationException("无法定位更新程序。");
        if (job.Id != id) throw new InvalidDataException("更新标识不符。");
        if (!recover && IsThisProcess(Member(root, job, Worker)) &&
            CurrentVersion == job.BeforeVersion && Matches(self, job.BeforeHash))
            return;
        string name = Path.GetFileName(self);
        if (recover && IsRecoveryName(name) && IsThisProcess(Member(root, job, name)) &&
            ((CurrentVersion == job.BeforeVersion && Matches(self, job.BeforeHash)) ||
             (CurrentVersion == job.Version && Matches(self, job.AfterHash))))
            return;
        throw new InvalidDataException("更新程序不匹配，已停止安装。");
    }

    static bool IsRecoveryName(string name) => name.Length == 44 &&
        name.StartsWith("Recover-", StringComparison.Ordinal) && name.EndsWith(".exe", StringComparison.Ordinal) &&
        IsId(name[8..^4]);

    static void Cleanup(string root)
    {
        try
        {
            var attempts = new List<(Job Job, Outcome? Outcome)>();
            foreach (string directory in Directory.EnumerateDirectories(Updates(root)))
            {
                string name = Path.GetFileName(directory);
                if (!IsId(name)) continue;
                try
                {
                    string receipt = Path.Combine(directory, "receipt");
                    if (!Exists(receipt)) continue;
                    Job job = ReadReceipt(receipt);
                    if (job.Id == name) attempts.Add((job, ReadOutcome(root, job)));
                }
                catch (Exception error) when (IsPackageError(error)) { }
            }
            var finished = attempts.Where(item => item.Outcome is not null)
                .OrderByDescending(item => item.Outcome!.Finished).ToArray();
            var latest = finished.FirstOrDefault();
            var retained = finished.FirstOrDefault(item => item.Outcome!.Result == "installed");
            if (latest.Outcome is { } latestOutcome)
            {
                string seen = Member(root, latest.Job, "seen");
                try
                {
                    if (!Exists(seen))
                    {
                        notice = latestOutcome.Result == "installed" ? "DiveCrate 更新完成。" :
                            "更新未完成，已恢复上一版。";
                        WriteState(root, seen, ProtectText(latest.Job.Id), overwrite: false);
                    }
                }
                catch (Exception error) when (IsPackageError(error)) { }
            }
            foreach (var (job, outcome) in attempts)
            {
                try
                {
                    bool keepReceipt = outcome is null || job.Id == latest.Job?.Id || job.Id == retained.Job?.Id;
                    CleanupAttempt(root, job, outcome, keepReceipt);
                }
                catch (Exception error) when (IsPackageError(error)) { }
            }
        }
        catch (Exception error) when (IsPackageError(error)) { }
    }

    static Outcome? ReadOutcome(string root, Job job)
    {
        string path = Member(root, job, "outcome");
        if (!Exists(path)) return null;
        try
        {
            var outcome = JsonSerializer.Deserialize<Outcome>(UnprotectText(ReadText(path, 4096)));
            return outcome is { Finished: > 0, Result: "installed" or "rolled-back" } &&
                outcome.Id == job.Id ? outcome : null;
        }
        catch (Exception error) when (IsPackageError(error)) { return null; }
    }

    static void CleanupAttempt(string root, Job job, Outcome? outcome, bool keepReceipt)
    {
        string directory = Attempt(root, job);
        string receipt = Path.Combine(directory, "receipt");
        DeleteVerified(Member(root, job, Worker), job.BeforeHash);
        DeleteVerified(Member(root, job, "package.zip"), job.PackageHash);
        DeleteVerified(Member(root, job, "replacement.exe"), job.AfterHash);
        foreach (string recovery in Directory.EnumerateFiles(directory, "Recover-*.exe"))
        {
            if (IsRecoveryName(Path.GetFileName(recovery)))
                DeleteVerified(recovery, job.BeforeHash, job.AfterHash);
        }
        if (keepReceipt || outcome is null) return;
        DeleteVerified(Member(root, job, "previous.exe"), job.BeforeHash);
        foreach (string tag in new[] { "confirmed", "seen" })
        {
            string marker = Member(root, job, tag);
            if (Exists(marker) && UnprotectText(ReadText(marker, 4096)) == job.Id)
                File.Delete(marker);
        }
        File.Delete(Member(root, job, "outcome"));
        // Keep the receipt when unidentified files are present.
        if (Directory.EnumerateFileSystemEntries(directory).Any(path => path != receipt)) return;
        File.Delete(receipt);
        Directory.Delete(directory);
    }

    static void DeleteVerified(string path, params string[] expected)
    {
        if (!Exists(path)) return;
        string digest;
        using (var file = UpdatePackage.OpenRead(path))
        {
            if (file.Length <= 0 || file.Length > UpdatePackage.MaxZip) return;
            digest = Convert.ToHexString(System.Security.Cryptography.SHA256.HashData(file));
        }
        if (expected.Contains(digest, StringComparer.Ordinal)) File.Delete(path);
    }

    static Process StartMain(string root, string hash, params string[] args) =>
        StartProcess(Target(root), root, hash, args);

    static Process StartProcess(string path, string root, string hash, string[] args)
    {
        using var proof = OpenMatch(path, hash);
        var info = new ProcessStartInfo(path)
        {
            UseShellExecute = false,
            CreateNoWindow = true,
            WorkingDirectory = root
        };
        foreach (string arg in args) info.ArgumentList.Add(arg);
        return Process.Start(info) ?? throw new IOException("无法启动更新程序。");
    }

    static long Started(Process process) => process.StartTime.ToUniversalTime().Ticks;

    static void WaitForParent(int id, long started)
    {
        Process parent;
        try { parent = Process.GetProcessById(id); }
        catch (ArgumentException) { return; }
        using (parent)
        {
            if (parent.HasExited) return;
            if (Started(parent) == started && !parent.WaitForExit(30_000))
                throw new IOException("旧版尚未退出，无法安装更新。");
        }
    }

    static bool IsThisProcess(string path) => string.Equals(Environment.ProcessPath, path, StringComparison.OrdinalIgnoreCase);

    static void RequireMain(string root)
    {
        if (!IsThisProcess(Target(root)))
            throw new InvalidOperationException("请以原文件名 DiveCrate.exe 运行后再安装更新。");
        DirectoryReady(Updates(root));
    }

    static void EnsureIdle(string root)
    {
        if (Exists(Marker(root))) throw new IOException("已有更新正在安装，请稍后重试。");
    }

    static string Temporary(string root, string suffix) => Path.Combine(Updates(root), Guid.NewGuid().ToString("N") + suffix);

    static void DirectoryReady(string path)
    {
        UpdatePackage.EnsureSafePath(path);
        Directory.CreateDirectory(path);
        UpdatePackage.EnsureSafePath(path);
    }

    static void CopyNew(string from, string to, long maxBytes = UpdatePackage.MaxZip)
    {
        using var input = UpdatePackage.OpenRead(from);
        long length = input.Length;
        if (length <= 0 || length > maxBytes)
            throw new InvalidDataException("更新文件超过允许大小。");
        bool created = false;
        try
        {
            using var output = NewFile(to);
            created = true;
            UpdatePackage.CopyBounded(input, output, length);
            output.Flush(flushToDisk: true);
        }
        catch
        {
            if (created) File.Delete(to);
            throw;
        }
    }

    static bool Exists(string path)
    {
        UpdatePackage.EnsureSafePath(path);
        return File.Exists(path) || Directory.Exists(path);
    }

    static void DeleteIfPresent(string path)
    {
        if (Exists(path)) File.Delete(path);
    }

    static string ReadText(string path, int maximum)
    {
        using var input = UpdatePackage.OpenRead(path);
        if (input.Length > maximum) throw new InvalidDataException("更新记录长度无效。");
        byte[] data = new byte[(int)input.Length];
        input.ReadExactly(data);
        return DecodeRecord(data);
    }

    static void WriteState(string root, string path, string value, bool overwrite)
    {
        string temporary = Temporary(root, ".tmp");
        UpdatePackage.EnsureSafePath(path);
        try
        {
            using (var output = NewFile(temporary))
            {
                output.Write(Encoding.UTF8.GetBytes(value));
                output.Flush(flushToDisk: true);
            }
            File.Move(temporary, path, overwrite);
        }
        finally { DeleteIfPresent(temporary); }
    }

    // Bind the recovery record to the Windows user who initiated the update.
    static string ProtectText(string value) => Convert.ToBase64String(Protect(
        Encoding.UTF8.GetBytes(value), decrypt: false));

    static string UnprotectText(string value) => DecodeRecord(
        Protect(Convert.FromBase64String(value), decrypt: true));

    static string DecodeRecord(byte[] bytes)
    {
        try { return new UTF8Encoding(false, true).GetString(bytes); }
        catch (DecoderFallbackException error) { throw new InvalidDataException("更新记录的文本格式无效。", error); }
    }

    static byte[] Protect(byte[] bytes, bool decrypt)
    {
        var pinned = GCHandle.Alloc(bytes, GCHandleType.Pinned);
        try
        {
            var input = new DataBlob { Size = bytes.Length, Data = pinned.AddrOfPinnedObject() };
            bool ok = decrypt
                ? CryptUnprotectData(ref input, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, 1, out var output)
                : CryptProtectData(ref input, "DiveCrate OTA", IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, 1, out output);
            if (!ok)
                throw new IOException("无法读取此 Windows 用户的更新记录。", new System.ComponentModel.Win32Exception());
            try
            {
                if (output.Size <= 0 || output.Size > 16_384)
                    throw new InvalidDataException("更新记录长度无效。");
                byte[] result = new byte[output.Size];
                Marshal.Copy(output.Data, result, 0, result.Length);
                return result;
            }
            finally { LocalFree(output.Data); }
        }
        finally { pinned.Free(); }
    }

    [StructLayout(LayoutKind.Sequential)]
    struct DataBlob { public int Size; public IntPtr Data; }

    [DllImport("crypt32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    static extern bool CryptProtectData(ref DataBlob data, string description, IntPtr entropy,
        IntPtr reserved, IntPtr prompt, int flags, out DataBlob result);

    [DllImport("crypt32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    static extern bool CryptUnprotectData(ref DataBlob data, IntPtr description, IntPtr entropy,
        IntPtr reserved, IntPtr prompt, int flags, out DataBlob result);

    [DllImport("kernel32.dll")]
    static extern IntPtr LocalFree(IntPtr handle);

    static FileStream NewFile(string path)
    {
        UpdatePackage.EnsureSafePath(path);
        return new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None);
    }

    static FileStream OpenMatch(string path, string hash)
    {
        var proof = UpdatePackage.OpenRead(path);
        try
        {
            if (Convert.ToHexString(System.Security.Cryptography.SHA256.HashData(proof)) == hash)
                return proof;
            throw new InvalidDataException("程序文件校验不符。");
        }
        catch
        {
            proof.Dispose();
            throw;
        }
    }

    static bool Matches(string path, string hash) =>
        Exists(path) && string.Equals(UpdatePackage.FileHash(path), hash, StringComparison.Ordinal);

    static FileStream OpenSession(string root)
    {
        string path = Path.Combine(Updates(root), "session.lock");
        if (!Exists(path))
        {
            try { using var starter = NewFile(path); }
            catch (IOException) when (Exists(path)) { }
        }
        return UpdatePackage.OpenRead(path);
    }

    static FileStream ExclusiveSession(string root)
    {
        string path = Path.Combine(Updates(root), "session.lock");
        for (int i = 0; ; i++)
        {
            UpdatePackage.EnsureSafePath(path);
            try { return new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.None); }
            catch (IOException error) when (IsSharingViolation(error) && i < 100) { Thread.Sleep(100); }
        }
    }

    static FileStream? TryAcquire(string root)
    {
        string path = Path.Combine(Updates(root), "update.lock");
        UpdatePackage.EnsureSafePath(path);
        try { return new FileStream(path, FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None); }
        catch (IOException error) when (IsSharingViolation(error)) { return null; }
    }

    static bool IsSharingViolation(IOException error) => (error.HResult & 0xFFFF) is 32 or 33;

    static FileStream Acquire(string root, int retries = 0)
    {
        for (int i = 0; ; i++)
        {
            if (TryAcquire(root) is { } lease) return lease;
            if (i == retries) throw new IOException("有另一个 DiveCrate 更新正在处理。");
            Thread.Sleep(80);
        }
    }
}
