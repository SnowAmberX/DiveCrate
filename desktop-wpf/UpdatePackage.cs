using System.Diagnostics;
using System.IO.Compression;
using System.Security.Cryptography;
using System.Text.Json.Serialization;

namespace DiveCrate;

internal static class UpdatePackage
{
    internal const long MaxZip = 64L * 1024 * 1024;
    const int MaxManifest = 16 * 1024;
    const int MaxSignature = 1024;
    internal const string Executable = "DiveCrate.exe";

    internal sealed record Manifest(
        [property: JsonPropertyName("schema")] int Schema,
        [property: JsonPropertyName("product")] string Product,
        [property: JsonPropertyName("platform")] string Platform,
        [property: JsonPropertyName("version")] string Version,
        [property: JsonPropertyName("bytes")] long Bytes,
        [property: JsonPropertyName("sha256")] string Sha256);

    internal static Version ParseVersion(string raw)
    {
        if (Version.TryParse(raw, out var version) && version.Build >= 0 &&
            version.Revision < 0 && version.ToString(3) == raw)
            return version;
        throw new InvalidDataException("更新包的版本号无效。");
    }

    internal static string ProductVersion(string path) =>
        (FileVersionInfo.GetVersionInfo(path).ProductVersion ?? "").Split('+')[0];

    internal static string FileHash(string path)
    {
        using var file = OpenRead(path);
        return Convert.ToHexString(SHA256.HashData(file));
    }

    internal static bool IsHash(string? hash) => hash is { Length: 64 } && hash.All(Uri.IsHexDigit);

    internal static FileStream OpenRead(string path)
    {
        EnsureSafePath(path);
        return new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read);
    }

    internal static void EnsureSafePath(string path)
    {
        for (string? part = Path.GetFullPath(path); part is not null; part = Path.GetDirectoryName(part))
        {
            try
            {
                if ((File.GetAttributes(part) & FileAttributes.ReparsePoint) != 0)
                    throw new IOException("更新目录或文件包含链接，无法继续。");
            }
            catch (FileNotFoundException) { }
            catch (DirectoryNotFoundException) { }
        }
    }

    internal static Manifest VerifyAndExtract(string zipPath, string destination, string publicKey,
        Version minimum, string? expectedVersion)
    {
        using var input = OpenRead(zipPath);
        if (input.Length <= 0 || input.Length > MaxZip)
            throw new InvalidDataException("更新压缩包大小无效。");
        using var archive = new ZipArchive(input, ZipArchiveMode.Read);
        if (archive.Entries.Count is < 3 or > 16)
            throw new InvalidDataException("更新压缩包的文件数无效。");
        var entries = new Dictionary<string, ZipArchiveEntry>(StringComparer.OrdinalIgnoreCase);
        foreach (ZipArchiveEntry entry in archive.Entries)
        {
            // Flat package. Only the executable is written, to the caller's fixed path.
            if (entry.FullName.Length is < 1 or > 120 ||
                entry.FullName.IndexOfAny(['/', '\\', ':']) >= 0 ||
                entry.FullName is "." or ".." ||
                !entries.TryAdd(entry.FullName, entry))
                throw new InvalidDataException("更新压缩包含目录或重复文件。");
        }

        byte[] metadata = ReadEntry(Required(entries, "update.json"), MaxManifest);
        byte[] sig = DecodeBase64(ReadEntry(Required(entries, "update.sig"), MaxSignature));
        VerifySignature(metadata, sig, publicKey);
        var manifest = JsonSerializer.Deserialize<Manifest>(metadata) ??
            throw new InvalidDataException("更新清单无效。");
        if (manifest is not { Schema: 1, Product: "DiveCrate", Platform: "win-x64" } ||
            manifest.Bytes <= 0 || manifest.Bytes > MaxZip ||
            !IsHash(manifest.Sha256) || string.IsNullOrEmpty(manifest.Version))
            throw new InvalidDataException("更新清单不适用于此软件。");

        Version version = ParseVersion(manifest.Version);
        if (version < minimum || (expectedVersion is not null && manifest.Version != expectedVersion))
            throw new InvalidDataException("更新版本不匹配，或早于当前版本。");
        ZipArchiveEntry binary = Required(entries, Executable);
        if (binary.Length != manifest.Bytes)
            throw new InvalidDataException("更新程序长度与签名清单不符。");

        EnsureSafePath(destination);
        bool created = false;
        try
        {
            byte[] hash;
            using (var executable = binary.Open())
            using (var output = new FileStream(destination, FileMode.CreateNew, FileAccess.Write, FileShare.None))
            using (var digest = IncrementalHash.CreateHash(HashAlgorithmName.SHA256))
            {
                created = true;
                CopyBounded(executable, output, manifest.Bytes, digest);
                output.Flush(flushToDisk: true);
                hash = digest.GetHashAndReset();
            }
            if (!Convert.ToHexString(hash).Equals(manifest.Sha256, StringComparison.OrdinalIgnoreCase) ||
                ProductVersion(destination) != manifest.Version)
                throw new InvalidDataException("更新程序内容或版本与签名清单不符。");
            return manifest;
        }
        catch
        {
            if (created) File.Delete(destination);
            throw;
        }
    }

    static ZipArchiveEntry Required(Dictionary<string, ZipArchiveEntry> entries, string name) =>
        entries.TryGetValue(name, out var entry) && entry.FullName == name ? entry :
            throw new InvalidDataException("更新包缺少 " + name + "。");

    static byte[] ReadEntry(ZipArchiveEntry entry, int maximum)
    {
        if (entry.Length <= 0 || entry.Length > maximum)
            throw new InvalidDataException("更新清单或签名长度无效。");
        using var input = entry.Open();
        using var result = new MemoryStream();
        CopyBounded(input, result, entry.Length);
        return result.ToArray();
    }

    static byte[] DecodeBase64(byte[] bytes)
    {
        try { return Convert.FromBase64String(System.Text.Encoding.ASCII.GetString(bytes)); }
        catch (FormatException ex) { throw new InvalidDataException("更新签名格式无效。", ex); }
    }

    static void VerifySignature(byte[] metadata, byte[] signature, string publicKey)
    {
        if (string.IsNullOrWhiteSpace(publicKey))
            throw new InvalidOperationException("此构建尚未配置更新验签公钥。");
        byte[] key = Convert.FromBase64String(publicKey);
        using var signer = ECDsa.Create();
        signer.ImportSubjectPublicKeyInfo(key, out int read);
        if (read != key.Length ||
            signer.ExportParameters(false).Curve.Oid.Value != "1.2.840.10045.3.1.7" ||
            signature.Length != 64 ||
            !signer.VerifyData(metadata, signature, HashAlgorithmName.SHA256,
                DSASignatureFormat.IeeeP1363FixedFieldConcatenation))
            throw new InvalidDataException("更新包签名验证失败。");
    }

    internal static void CopyBounded(Stream source, Stream destination, long length, IncrementalHash? hash = null)
    {
        byte[] buffer = new byte[64 * 1024];
        long remaining = length;
        while (remaining > 0)
        {
            int read = source.Read(buffer, 0, (int)Math.Min(remaining, buffer.Length));
            if (read == 0) throw new InvalidDataException("更新文件提前结束。");
            destination.Write(buffer, 0, read);
            hash?.AppendData(buffer, 0, read);
            remaining -= read;
        }
        if (source.ReadByte() != -1) throw new InvalidDataException("更新文件超过声明长度。");
    }
}
