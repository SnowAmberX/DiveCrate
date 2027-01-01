using System.Diagnostics;
using System.Net.Http;
using System.Threading;
using System.Windows.Threading;
using Microsoft.Win32;

namespace DiveCrate;

internal sealed partial class MainWindow
{
    bool updateSessionStarted, catalogBusy, manualCheck, stagingUpdate, applyRequested;
    string updateMessage = "", availableVersion = "", updateNotes = "", previewTag = "", stagedVersion = "";
    int updateBytes, percent;
    CancellationTokenSource? updateCancellation;
    Task pendingProbe = Task.CompletedTask;
    TaskCompletionSource? transferFinished;
    bool waitingForCleanup;

    async void CloseAfterCleanup()
    {
        waitingForCleanup = true;
        IsEnabled = false;
        await Task.Yield();
        updateCancellation?.Cancel();
        // A normal exit must not strand the verification EXE or a partial download.
        await pendingProbe.ConfigureAwait(ConfigureAwaitOptions.ContinueOnCapturedContext |
            ConfigureAwaitOptions.SuppressThrowing);
        if (transferFinished != null) await transferFinished.Task;
        waitingForCleanup = false;
        IsEnabled = true;
        Close();
    }
    bool TransferBusy => updateCancellation != null || stagingUpdate;
    bool UpdateBadge => stagedVersion != "" || Newer || TransferBusy;
    bool Newer => availableVersion != "" && Version.TryParse(S("app-version"), out var local)
        && Version.TryParse(availableVersion, out var remote) && remote > local;

    async void StartUpdateSession()
    {
#if DESKTOP_TESTS
        if (checkEmptyLibrary) return;
#endif
        if (updateSessionStarted || finished || !UpdateTransaction.IsStartupProbe && !B("ready")) return;
        updateSessionStarted = true;
        await Dispatcher.InvokeAsync(() => { }, DispatcherPriority.ApplicationIdle);
        if (finished) return;
        try
        {
            if (UpdateTransaction.IsStartupProbe)
            {
                if (!IsLoaded || !IsVisible || !B("ready") || B("loading") ||
                    S("app-version") != UpdatePackage.ProductVersion(Environment.ProcessPath!))
                    throw new InvalidDataException("新版资料库或窗口未就绪。");
                UpdateTransaction.ConfirmStartup();
                IsEnabled = true;
                ShowUpdateNotice("已更新到 v" + S("app-version") + "。");
                _ = Task.Run(EmbeddedHost.CleanPrevious);
                return;
            }
            if (UpdateTransaction.Notice() is { } notice) ShowUpdateNotice(notice);
            if (!B("ready")) return;
            _ = Task.Run(EmbeddedHost.CleanPrevious);
            var probe = Task.Run(UpdateTransaction.PendingVersion);
            pendingProbe = probe;
            var pending = await probe;
            if (finished) return;
            if (pending != null && !TransferBusy && !applyRequested && stagedVersion == "")
            {
                stagedVersion = pending;
                Refresh();
            }
            // Startup checks never hold the UI or the library command queue.
            await Task.Delay(TimeSpan.FromSeconds(12));
            if (!finished && !applyRequested && B("ready") && B("check-on-startup") &&
                !manualCheck && !TransferBusy) CheckCatalog(false);
        }
        catch (Exception e)
        {
            if (UpdateTransaction.IsStartupProbe) { Application.Current.Shutdown(1); return; }
            updateMessage = e.Message;
            if (!finished) Refresh();
        }
    }

    void ShowUpdateNotice(string message)
    {
        updateMessage = message;
        if (Working) ShowDialogPanel("updates");
    }

    void OpenUpdates()
    {
        ShowDialogPanel("updates");
        if (!catalogBusy && !TransferBusy && stagedVersion == "") CheckCatalog(true);
    }

    void CheckCatalog(bool manual)
    {
        if (catalogBusy || TransferBusy || applyRequested || finished) return;
        manualCheck = manual;
        catalogBusy = true;
        updateMessage = "正在检查 GitHub 发布记录…";
        Send("manager-catalog", manual);
        if (Modal == "updates") Refresh();
    }

    void ReceiveCatalog(JsonElement data)
    {
        if (!catalogBusy || finished) return;
        catalogBusy = false;
        if (TransferBusy) return;
        availableVersion = data.S("version");
        previewTag = data.S("preview");
        updateNotes = data.S("notes");
        updateBytes = data.N("bytes");
        string tag = data.S("stable");
        updateMessage = data.S("error") is { Length: > 0 } error ? error :
            tag == "" ? "还没有公开的正式版。" :
            availableVersion == "" ? $"找到 {tag}，但没有匹配的 Windows x64 包。" :
            Newer ? $"发现正式版 v{availableVersion}" :
            availableVersion == S("app-version") ? "当前已是最新正式版。" : "当前版本比公开版本更新。";
        if (Newer && stagedVersion == "" && !manualCheck && B("check-on-startup") && B("auto-download"))
            PrepareUpdate(null);
        Refresh();
    }

    bool HandleUpdateDrop(string[] files)
    {
        if (sample != null || !files.Any(IsUpdateZip)) return false;
        ShowDialogPanel("updates");
        if (files.Length != 1)
        {
            updateMessage = "一次只能拖入一个管理器更新包，请与 MOD 分开操作。";
            Refresh();
        }
        else PrepareUpdate(files[0]);
        return true;
    }

    static bool IsUpdateZip(string path) =>
        Path.GetFileName(path).StartsWith("DiveCrate-", StringComparison.OrdinalIgnoreCase)
        && path.EndsWith("-win-x64.zip", StringComparison.OrdinalIgnoreCase);

    void PickUpdate()
    {
        var pick = new OpenFileDialog { Title = "选择官方 DiveCrate 更新包", Filter = "更新包|*.zip" };
        if (pick.ShowDialog(this) == true) PrepareUpdate(pick.FileName);
    }

    async void PrepareUpdate(string? local)
    {
        if (TransferBusy || applyRequested || finished || waitingForCleanup) return;
        using var cancel = new CancellationTokenSource();
        updateCancellation = cancel;
        transferFinished = new(TaskCreationOptions.RunContinuationsAsynchronously);
        string? temporary = null;
        string? expected = local == null ? availableVersion : null;
        try
        {
            percent = 0;
            if (expected != null)
            {
                updateMessage = $"正在下载 v{expected}…";
                Refresh();
                var progress = new Progress<int>(p =>
                {
                    if (updateCancellation != cancel || stagingUpdate || finished) return;
                    percent = p;
                    if (Modal == "updates") Refresh();
                });
                temporary = await UpdateDownload.Fetch(expected, updateBytes, progress, cancel.Token);
            }
            cancel.Token.ThrowIfCancellationRequested();
            if (finished) return;
            stagingUpdate = true;
            updateMessage = "正在验证更新签名与程序内容…";
            Refresh();
            stagedVersion = await Task.Run(() => UpdateTransaction.Stage(local ?? temporary!, expected));
            updateMessage = "更新包已验证。确认后将关闭并重启管理器。";
        }
        catch (OperationCanceledException)
        {
            updateMessage = cancel.IsCancellationRequested ? "已取消下载。" : "下载超时，请重试。";
        }
        catch (Exception e)
        {
            updateMessage = e is HttpRequestException ? "无法下载，可重试或选择本地官方 ZIP。" : "未安装更新 · " + e.Message;
        }
        finally
        {
            stagingUpdate = false;
            updateCancellation = null;
            if (temporary != null)
            {
                try { File.Delete(temporary); }
                catch (Exception e) when (e is IOException or UnauthorizedAccessException) { }
            }
            transferFinished.TrySetResult();
            transferFinished = null;
            if (!finished) Refresh();
        }
    }

    async void DiscardUpdate()
    {
        if (TransferBusy || applyRequested || finished || stagedVersion == "") return;
        stagingUpdate = true;
        updateMessage = "正在核对暂存文件…";
        Refresh();
        try
        {
            string version = stagedVersion;
            await Task.Run(() => UpdateTransaction.DiscardPending(version));
            stagedVersion = "";
            updateMessage = "已取消暂存，当前程序保持不变。";
        }
        catch (Exception e) { updateMessage = e.Message; }
        finally
        {
            stagingUpdate = false;
            if (!finished) Refresh();
        }
    }

    void ConfirmRestart()
    {
        if (TransferBusy || applyRequested || stagedVersion == "" || finished || Modal != "updates") return;
        if (!B("ready") || B("loading") || !B("can-default"))
        {
            updateMessage = "请等待操作完成，并在可用的非 C 盘便携目录中安装更新。";
            Refresh();
            return;
        }
        applyRequested = true;
        IsEnabled = false;
        Send("shutdown");
    }

    Control UpdatePanel()
    {
        var body = Stack(12);
        body.Margin = new Thickness(Compact ? 14 : 22);
        body.Children.Add(Cells("*,Auto", 8, DialogLabel("管理器更新", 21, weight: 750), DialogCloseButton()));
        body.Children.Add(DialogLabel("当前版本   v" + S("app-version") + "   ·   Windows x64", 13, Dim));
        if (updateMessage != "") body.Children.Add(DialogLabel(updateMessage, 14, Ink, 550, true));
        if (TransferBusy)
        {
            if (!stagingUpdate)
            {
                body.Children.Add(Cells("*,56", 10, Meter(percent / 100d, 0, 6), DialogLabel(percent + "%", 13, Gold)));
                body.Children.Add(Sized(Btn("取消下载", () => updateCancellation?.Cancel()), h: 34));
            }
        }
        else if (stagedVersion != "")
        {
            bool repair = stagedVersion == S("app-version");
            body.Children.Add(DialogLabel($"已就绪   v{stagedVersion}  ·  " +
                (repair ? "重新安装当前版本" : "更新管理器"), 15, Gold, 650, true));
            body.Children.Add(DialogLabel("保留资料库、预设和已部署的 MOD。新版启动失败时会尝试恢复原程序。", 13, Dim, wrap: true));
            var restart = Btn(repair ? "重启并修复" : "重启并安装", ConfirmRestart, primary: true);
            restart.IsEnabled = B("ready") && !B("loading") && B("can-default");
            if (!restart.IsEnabled) body.Children.Add(DialogLabel("请先在非 C 盘的可写目录打开资料库，并等当前操作完成。", 13, Gold, wrap: true));
            body.Children.Add(Sized(Cells("*,*", 10, Btn("稍后", CloseDialog), restart), h: 36));
            body.Children.Add(Sized(Btn("取消暂存", DiscardUpdate, quiet: true), h: 32));
            if (Newer && Version.Parse(availableVersion) > Version.Parse(stagedVersion))
                body.Children.Add(Sized(Btn($"改为下载 v{availableVersion}", () => PrepareUpdate(null)), h: 36));
        }
        else if (!catalogBusy)
        {
            if (B("check-prerelease") && previewTag != "")
                body.Children.Add(DialogLabel("测试版   " + previewTag + "  ·  可在发布页查看", 13, Dim, wrap: true));
            if (Newer && updateNotes != "")
                body.Children.Add(DialogLabel(updateNotes, 13, Dim, wrap: true));
            if (Newer || availableVersion == S("app-version") && updateBytes > 0)
            {
                string label = (Newer ? "下载新版" : "下载同版本修复包") + $"   {updateBytes / 1048576d:F2} MiB";
                body.Children.Add(Sized(Btn(label, () => PrepareUpdate(null), primary: true), h: 38));
            }
        }
        if (!TransferBusy)
        {
            var check = Btn("重新检查", () => CheckCatalog(true), quiet: true);
            check.IsEnabled = !catalogBusy;
            body.Children.Add(Sized(Cells("*,*,*", 6, Btn("选择更新包", PickUpdate), check,
                Btn("发布页", OpenReleases, quiet: true)), h: 34));
        }
        return DialogSurface(Scroll("updates", body), Math.Min(488, W - 28), H - 44);
    }

    void OpenReleases()
    {
        try { Process.Start(new ProcessStartInfo(UpdateDownload.Releases) { UseShellExecute = true }); }
        catch (Exception) { updateMessage = "无法打开浏览器，请稍后重试。"; Refresh(); }
    }
}
