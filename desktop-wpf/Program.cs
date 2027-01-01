global using System;
global using System.Collections.Generic;
global using System.IO;
global using System.Linq;
global using System.Text.Json;
global using System.Threading.Tasks;
global using System.Windows;
global using System.Windows.Automation;
global using System.Windows.Controls;
global using System.Windows.Input;
global using System.Windows.Media;
global using System.Windows.Threading;
global using Button = DiveCrate.ViewButton;
global using Control = System.Windows.FrameworkElement;
global using Grid = DiveCrate.TrackGrid;
global using StackPanel = DiveCrate.SpacedStack;
using System.Diagnostics;
using System.Text;
using System.Threading.Channels;

namespace DiveCrate;

internal static class Program
{
    internal static bool UnderGame(string path)
    {
        for (var dir = new DirectoryInfo(path); dir != null; dir = dir.Parent)
            if (dir.Name.Equals("Helldivers 2", StringComparison.OrdinalIgnoreCase) ||
                dir.Name.Equals("Helldivers2", StringComparison.OrdinalIgnoreCase) ||
                File.Exists(Path.Combine(dir.FullName, "bin", "helldivers2.exe")) ||
                File.Exists(Path.Combine(dir.FullName, "helldivers2.exe"))) return true;
        return false;
    }

    [STAThread]
    static int Main(string[] args)
    {
#if DESKTOP_TESTS
        if (args is ["--self-test"]) return Checks.Run();
#endif
#if DEBUG || DESKTOP_TESTS
        bool skipUpdateEntry = args.Contains("--preview") || args is ["--check-empty-library"];
#else
        const bool skipUpdateEntry = false;
#endif
        if (UnderGame(AppContext.BaseDirectory))
        {
            MessageBox.Show("请把 DiveCrate 移到游戏目录以外的可写文件夹再打开。", "DiveCrate",
                MessageBoxButton.OK, MessageBoxImage.Warning);
            return 1;
        }
        if (!skipUpdateEntry && UpdateTransaction.Enter(args) is int result) return result;
        var application = new Application();
        application.Resources.MergedDictionaries.Add(new ResourceDictionary
        {
            Source = new Uri("/DiveCrate;component/Controls.xaml", UriKind.Relative)
        });
        return application.Run(new MainWindow(args));
    }
}

internal static class Fields
{
    public static string S(this JsonElement row, string key) =>
        row.ValueKind == JsonValueKind.Object && row.TryGetProperty(key, out var v) ? v.ToString() : "";
    public static int N(this JsonElement row, string key) =>
        int.TryParse(row.S(key), out var n) ? n : 0;
    public static bool B(this JsonElement row, string key) =>
        row.ValueKind == JsonValueKind.Object && row.TryGetProperty(key, out var v) && v.ValueKind == JsonValueKind.True;
    public static string[] Strings(this JsonElement row, string key) =>
        row.TryGetProperty(key, out var v) && v.ValueKind == JsonValueKind.Array ?
            v.EnumerateArray().Select(value => value.ToString()).ToArray() : [];
}

internal sealed class HostSession : IDisposable
{
    readonly Process process = new();
    readonly Channel<string> pending = Channel.CreateUnbounded<string>(new UnboundedChannelOptions { SingleReader = true });
    Task? started, listening;
    bool stopped;

    internal static ProcessStartInfo StartInfo(string? sample, bool compact, string? hostPath = null)
    {
        var info = new ProcessStartInfo
        {
            UseShellExecute = false,
            CreateNoWindow = true,
            WorkingDirectory = AppContext.BaseDirectory,
            RedirectStandardInput = true,
            RedirectStandardOutput = true,
            StandardInputEncoding = new UTF8Encoding(false),
            StandardOutputEncoding = Encoding.UTF8
        };
        if (sample is null)
            info.FileName = hostPath ?? throw new ArgumentNullException(nameof(hostPath));
        else
        {
#if DEBUG || DESKTOP_TESTS
            info.FileName = Environment.GetEnvironmentVariable("DIVECRATE_PREVIEW_NODE") ?? "node";
            info.ArgumentList.Add(Path.GetFullPath(sample));
            info.ArgumentList.Add("--host");
            if (compact) info.ArgumentList.Add("--compact");
#else
            throw new InvalidOperationException("本构建未启用界面预览。");
#endif
        }
        return info;
    }

    public void Start(string? sample, bool compact) => started = Task.Run(() =>
    {
        using var verified = sample is null ? EmbeddedHost.Open() : null;
        process.StartInfo = StartInfo(sample, compact, verified?.Name);
        process.Start();
    });

    public void Listen(Action<JsonElement> receive, Action<string?> ended)
    {
        if (!stopped && listening is null)
            listening = Receive(started ?? throw new InvalidOperationException(), receive, ended);
    }

    async Task Receive(Task startup, Action<JsonElement> receive, Action<string?> ended)
    {
        var dispatcher = Dispatcher.CurrentDispatcher;
        try
        {
            await startup.ConfigureAwait(false);
            var writer = Pump();
            bool acknowledged = false;
            try
            {
                while (await process.StandardOutput.ReadLineAsync().ConfigureAwait(false) is { } line)
                {
                    JsonElement msg = JsonSerializer.Deserialize<JsonElement>(line);
                    if (msg.S("type") == "shutdown") acknowledged = true;
                    else _ = dispatcher.BeginInvoke(new Action(() => receive(msg)));
                }
            }
            finally
            {
                pending.Writer.TryComplete();
                await writer.ConfigureAwait(false);
            }
            await process.WaitForExitAsync().ConfigureAwait(false);
            _ = dispatcher.BeginInvoke(new Action(() => ended(acknowledged && process.ExitCode == 0
                ? null : "资料库进程已停止，请关闭窗口后重新打开。")));
        }
        catch (Exception e)
        {
            pending.Writer.TryComplete();
            string hint = e is UnauthorizedAccessException || e is System.ComponentModel.Win32Exception { NativeErrorCode: 5 }
                ? "请将 DiveCrate 移到你有写入权限的目录后重新打开。"
                : e.Message;
            _ = dispatcher.BeginInvoke(new Action(() => ended("无法连接资料库进程 · " + hint)));
        }
    }

    async Task Pump()
    {
        try
        {
            await foreach (var line in pending.Reader.ReadAllAsync().ConfigureAwait(false))
                await process.StandardInput.WriteLineAsync(line).ConfigureAwait(false);
        }
        catch (IOException) { /* EOF on stdout carries the exit status. */ }
        finally { CloseInput(); }
    }

    void CloseInput()
    {
        try { process.StandardInput.Close(); }
        catch (IOException) { }
        catch (InvalidOperationException) { }
    }

    public static string Encode(string name, object[] args) => JsonSerializer.Serialize(new { @event = name, args });
    public void Send(string name, params object[] args) => pending.Writer.TryWrite(Encode(name, args));

    public void Dispose()
    {
        if (stopped) return;
        stopped = true;
        pending.Writer.TryComplete();
        _ = Release(listening, started);
    }

    async Task Release(Task? listener, Task? startup)
    {
        try
        {
            if (listener is not null) await listener.ConfigureAwait(false);
            else if (startup is not null)
            {
                try { await startup.ConfigureAwait(false); }
                catch (Exception) { return; } // No window remains to show a startup failure.
                CloseInput();
            }
        }
        finally { process.Dispose(); }
    }
}
