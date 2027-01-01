using System.Net;
using System.Net.Http;
using System.Threading;

namespace DiveCrate;

internal static class UpdateDownload
{
    internal const string Releases = "https://github.com/SnowAmberX/DiveCrate/releases";
    static readonly HttpClient Client = new(new HttpClientHandler
    {
        AllowAutoRedirect = false,
        UseCookies = false
    }) { Timeout = Timeout.InfiniteTimeSpan };

    internal static async Task<string> Fetch(string number, int size, IProgress<int> progress,
        CancellationToken cancel, HttpClient? transport = null)
    {
        _ = UpdatePackage.ParseVersion(number);
        if (size <= 0 || size > UpdatePackage.MaxZip) throw new InvalidDataException("更新包大小不受支持。");
        var url = new Uri($"{Releases}/download/v{number}/DiveCrate-{number}-win-x64.zip");
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(cancel);
        timeout.CancelAfter(TimeSpan.FromMinutes(3));
        var token = timeout.Token;
        for (int hop = 0; hop <= 4; hop++)
        {
            if (url.Scheme != "https" || !url.IsDefaultPort || url.UserInfo != "" ||
                url.Host is not ("github.com" or "release-assets.githubusercontent.com" or
                    "objects.githubusercontent.com" or "github-releases.githubusercontent.com"))
                throw new InvalidDataException("更新下载地址不属于 GitHub。");
            using var request = new HttpRequestMessage(HttpMethod.Get, url);
            request.Headers.UserAgent.ParseAdd("DiveCrate-Updater/1");
            using var response = await (transport ?? Client).SendAsync(request,
                HttpCompletionOption.ResponseHeadersRead, token).ConfigureAwait(false);
            if (response.StatusCode is HttpStatusCode.Found or HttpStatusCode.MovedPermanently or
                HttpStatusCode.SeeOther or HttpStatusCode.TemporaryRedirect or HttpStatusCode.PermanentRedirect
                && response.Headers.Location is { } location)
            {
                url = new Uri(url, location);
                continue;
            }
            if (response.StatusCode != HttpStatusCode.OK)
                throw new IOException($"GitHub 下载失败（{(int)response.StatusCode}）。可从发布页下载官方 ZIP 后手动选择。");
            if (response.Content.Headers.ContentLength is long length && length != size)
                throw new InvalidDataException("下载大小与发布记录不一致，请重新检查。");
            string path = Path.Combine(AppContext.BaseDirectory, "Data", "Updates", $"download-{Guid.NewGuid():N}.tmp");
            UpdatePackage.EnsureSafePath(path);
            bool created = false;
            try
            {
                await using var input = await response.Content.ReadAsStreamAsync(token).ConfigureAwait(false);
                await using var output = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None,
                    65536, FileOptions.Asynchronous);
                created = true;
                var buffer = new byte[65536];
                int total = 0, percent = -1;
                while (await input.ReadAsync(buffer, token).ConfigureAwait(false) is int read && read > 0)
                {
                    if (read > size - total) throw new InvalidDataException("更新包超出了预期大小。");
                    await output.WriteAsync(buffer.AsMemory(0, read), token).ConfigureAwait(false);
                    total += read;
                    int value = (int)(100L * total / size);
                    if (value != percent) progress.Report(percent = value);
                }
                if (total != size) throw new EndOfStreamException("更新包未下载完整，请重试。");
                return path;
            }
            catch
            {
                if (created) File.Delete(path);
                throw;
            }
        }
        throw new IOException("GitHub 重定向次数过多，请稍后重试。");
    }
}

#if DESKTOP_TESTS
internal static class UpdateDownloadTests
{
    sealed class Handler(string scenario) : HttpMessageHandler
    {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken token)
        {
            if (request.RequestUri!.Host == "github.com")
            {
                if (request.RequestUri.AbsolutePath != "/SnowAmberX/DiveCrate/releases/download/v1.2.3/DiveCrate-1.2.3-win-x64.zip")
                    throw new InvalidOperationException("非预期的下载路径");
                var redirect = new HttpResponseMessage(HttpStatusCode.Found);
                redirect.Headers.Location = new Uri(scenario == "redirect" ? "https://invalid.example/a" :
                    "https://release-assets.githubusercontent.com/test");
                return Task.FromResult(redirect);
            }
            return Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK)
            {
                Content = new ByteArrayContent([1, 2, 3])
            });
        }
    }

    internal static void Run()
    {
        Directory.CreateDirectory(Path.Combine(AppContext.BaseDirectory, "Data", "Updates"));
        foreach (var scenario in new[] { "ok", "redirect", "size" })
        {
            using var client = new HttpClient(new Handler(scenario));
            try
            {
                var path = UpdateDownload.Fetch("1.2.3", scenario == "size" ? 2 : 3, new Progress<int>(),
                    CancellationToken.None, client).GetAwaiter().GetResult();
                try
                {
                    if (scenario != "ok" || !File.ReadAllBytes(path).SequenceEqual(new byte[] { 1, 2, 3 }))
                        throw new InvalidOperationException("下载验证错误");
                }
                finally { File.Delete(path); }
            }
            catch (InvalidDataException) when (scenario != "ok") { }
        }
    }
}
#endif
