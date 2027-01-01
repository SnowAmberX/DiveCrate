#if DESKTOP_TESTS
using System.Diagnostics;
using System.IO.Compression;
using System.Security.Cryptography;
using System.Text;

namespace DiveCrate;

internal static class UpdateTests
{
    internal static void Run()
    {
        string root = Path.Combine(Path.GetTempPath(), "DiveCrate-update-check-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(root);
        try
        {
            using var key = ECDsa.Create(ECCurve.NamedCurves.nistP256);
            using var unrelated = ECDsa.Create(ECCurve.NamedCurves.nistP256);
            string trust = Convert.ToBase64String(key.ExportSubjectPublicKeyInfo());
            string sample = typeof(UpdateTests).Assembly.Location;
            byte[] payload = File.ReadAllBytes(sample);
            string version = UpdatePackage.ProductVersion(sample);
            var floor = UpdatePackage.ParseVersion(version);
            var manifest = new UpdatePackage.Manifest(1, "DiveCrate", "win-x64", version, payload.Length,
                Convert.ToHexString(SHA256.HashData(payload)));
            byte[] metadata = JsonSerializer.SerializeToUtf8Bytes(manifest);
            byte[] Sign(byte[] bytes) => Encoding.ASCII.GetBytes(Convert.ToBase64String(
                key.SignData(bytes, HashAlgorithmName.SHA256, DSASignatureFormat.IeeeP1363FixedFieldConcatenation)));

            string zip = Path.Combine(root, "valid.zip");
            string candidate = Path.Combine(root, "candidate.exe");
            CreateZip(zip, metadata, Sign(metadata), payload);
            var result = UpdatePackage.VerifyAndExtract(zip, candidate, trust, floor, version);
            if (result != manifest || !File.ReadAllBytes(candidate).AsSpan().SequenceEqual(payload))
                throw new InvalidOperationException("已签名更新包的回读不符。");

            ExpectRejected(() => UpdatePackage.VerifyAndExtract(zip, candidate, trust, floor, version));
            if (!File.ReadAllBytes(candidate).AsSpan().SequenceEqual(payload))
                throw new InvalidOperationException("更新覆盖了已有文件。");

            string rejected = Path.Combine(root, "rejected.exe");
            CheckRejected(() => UpdatePackage.VerifyAndExtract(zip, rejected, trust, floor, "0.0.0"));
            CheckRejected(() => UpdatePackage.VerifyAndExtract(zip, rejected,
                Convert.ToBase64String(unrelated.ExportSubjectPublicKeyInfo()), floor, version));
            var higher = new Version(floor.Major + 1, 0, 0);
            CheckRejected(() => UpdatePackage.VerifyAndExtract(zip, rejected, trust, higher, null));

            string badMetadata = Path.Combine(root, "metadata.zip");
            CreateZip(badMetadata, JsonSerializer.SerializeToUtf8Bytes(manifest with { Platform = "win-arm64" }),
                Sign(metadata), payload);
            CheckRejected(() => UpdatePackage.VerifyAndExtract(badMetadata, rejected, trust, floor, version));

            string wrongPlatform = Path.Combine(root, "platform.zip");
            var other = JsonSerializer.SerializeToUtf8Bytes(manifest with { Platform = "win-arm64" });
            CreateZip(wrongPlatform, other, Sign(other), payload);
            CheckRejected(() => UpdatePackage.VerifyAndExtract(wrongPlatform, rejected, trust, floor, version));

            string wrongVersion = Path.Combine(root, "version.zip");
            other = JsonSerializer.SerializeToUtf8Bytes(manifest with { Version = higher.ToString(3) });
            CreateZip(wrongVersion, other, Sign(other), payload);
            CheckRejected(() => UpdatePackage.VerifyAndExtract(wrongVersion, rejected, trust, floor, null));

            string wrongData = Path.Combine(root, "hash.zip");
            payload[^1] ^= 1;
            CreateZip(wrongData, metadata, Sign(metadata), payload);
            CheckRejected(() => UpdatePackage.VerifyAndExtract(wrongData, rejected, trust, floor, version));

            string sibling = Path.Combine(root, "nested.zip");
            CreateZip(sibling, metadata, Sign(metadata), payload, "../unknown.txt");
            CheckRejected(() => UpdatePackage.VerifyAndExtract(sibling, rejected, trust, floor, version));
            string duplicate = Path.Combine(root, "duplicate.zip");
            CreateZip(duplicate, metadata, Sign(metadata), payload, "divecrate.EXE");
            CheckRejected(() => UpdatePackage.VerifyAndExtract(duplicate, rejected, trust, floor, version));

            void CheckRejected(Action action)
            {
                ExpectRejected(action);
                if (File.Exists(rejected)) throw new InvalidOperationException("拒绝更新后留下了候选程序。");
            }
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    static void ExpectRejected(Action action)
    {
        try { action(); }
        catch (Exception error) when (error is IOException or InvalidDataException) { return; }
        throw new InvalidOperationException("有问题的更新包意外通过。");
    }

    static void CreateZip(string path, byte[] metadata, byte[] signature, byte[] exe, string? extra = null)
    {
        using var stream = File.Create(path);
        using var archive = new ZipArchive(stream, ZipArchiveMode.Create);
        Write("update.json", metadata);
        Write("update.sig", signature);
        Write(UpdatePackage.Executable, exe);
        if (extra is not null) Write(extra, [1]);
        void Write(string name, byte[] data)
        {
            using var entry = archive.CreateEntry(name, CompressionLevel.NoCompression).Open();
            entry.Write(data);
        }
    }
}
#endif
