using System;
using System.IO;
using System.Reflection;
using System.Security.Cryptography;

namespace DiveCrate;

internal static class EmbeddedHost
{
    const string Payload = "DiveCrate.Host.exe";
    const string Digest = "DiveCrate.Host.sha256";

    static Assembly Assembly => typeof(EmbeddedHost).Assembly;

    public static FileStream Open()
    {
        using var recipe = Assembly.GetManifestResourceStream(Digest)
            ?? throw new IOException("此构建未嵌入资料库程序。");
        using var digest = new StreamReader(recipe);
        var hash = digest.ReadToEnd().Trim().ToUpperInvariant();
        if (hash.Length != 64 || !hash.All(Uri.IsHexDigit))
            throw new IOException("嵌入的资料库程序校验值无效。");

        string directory = Path.Combine(AppContext.BaseDirectory, "Data", "Runtime");
        UpdatePackage.EnsureSafePath(directory);
        Directory.CreateDirectory(directory);
        UpdatePackage.EnsureSafePath(directory);
        var destination = Path.Combine(directory, $"DiveCrate.Core-{hash}.exe");
        if (TryOpenVerified(destination, hash) is { } existing) return existing;

        string staged = Path.Combine(directory, $".divecrate-host-{Guid.NewGuid():N}.tmp");
        bool created = false;
        try
        {
            using (var resource = Assembly.GetManifestResourceStream(Payload)
                ?? throw new IOException("找不到嵌入的资料库程序。"))
            using (var output = new FileStream(staged, FileMode.CreateNew, FileAccess.Write, FileShare.None))
            {
                created = true;
                resource.CopyTo(output);
            }

            using (var proof = TryOpenVerified(staged, hash)
                ?? throw new IOException("资料库程序暂存文件已丢失。")) { }

            try
            {
                File.Move(staged, destination);
                created = false;
            }
            catch (IOException)
            {
                // Another start may have published the same payload first.
                if (TryOpenVerified(destination, hash) is { } winner) return winner;
                throw;
            }

            return TryOpenVerified(destination, hash)
                ?? throw new IOException("资料库程序生成后已丢失。");
        }
        finally
        {
            if (created) File.Delete(staged);
        }
    }

    // After a healthy launch only, remove obsolete, intact controller copies.
    // A failed probe, mismatched hash, link or locked file must never trigger recovery.
    internal static void CleanPrevious()
    {
        var root = AppContext.BaseDirectory;
        try
        {
            using var digest = new StreamReader(Assembly.GetManifestResourceStream(Digest)!);
            string current = digest.ReadToEnd().Trim().ToUpperInvariant();
            if (!UpdatePackage.IsHash(current)) return;
            Clean(root, ".divecrate-host-", null);
            Clean(Path.Combine(root, "Data", "Runtime"), "DiveCrate.Core-", current);
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException) { }
    }

    static void Clean(string directory, string prefix, string? keep)
    {
        UpdatePackage.EnsureSafePath(directory);
        foreach (var file in Directory.EnumerateFiles(directory, prefix + "*.exe"))
        {
            var name = Path.GetFileName(file);
            if (name.Length != prefix.Length + 68 || !name.StartsWith(prefix, StringComparison.Ordinal)
                || !name.EndsWith(".exe", StringComparison.Ordinal)) continue;
            string hash = name[prefix.Length..^4];
            if (!UpdatePackage.IsHash(hash) || hash == keep) continue;
            try
            {
                if (new FileInfo(file).Length > UpdatePackage.MaxZip) continue;
                using (var verified = TryOpenVerified(file, hash))
                    if (verified == null) continue;
                File.Delete(file);
            }
            catch (Exception e) when (e is IOException or UnauthorizedAccessException) { }
        }
    }

    static FileStream? TryOpenVerified(string path, string expected)
    {
        FileAttributes attributes;
        try { attributes = File.GetAttributes(path); }
        catch (FileNotFoundException) { return null; }
        if ((attributes & (FileAttributes.ReparsePoint | FileAttributes.Directory)) != 0)
            throw new IOException("同名资料库程序路径不是普通文件。");

        // Hold the verified file against writes and replacement until Process.Start returns.
        var stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read);
        try
        {
            if (!Convert.ToHexString(SHA256.HashData(stream)).Equals(expected, StringComparison.Ordinal))
                throw new IOException("同名资料库程序校验不符。请核对程序目录中的文件。");
            return stream;
        }
        catch
        {
            stream.Dispose();
            throw;
        }
    }
}
