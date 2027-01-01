using System.Windows.Interop;
using System.Windows.Media.Imaging;
using Microsoft.Win32;

namespace DiveCrate;

internal sealed partial class MainWindow : Window
{
    readonly Dictionary<string, JsonElement> state = [];
    readonly HostSession host = new();
    readonly string? sample;
#if DEBUG || DESKTOP_TESTS
    readonly string? screenshot;
    bool takingShot;
#endif
    readonly bool compactSample;
    readonly Dictionary<string, Vector> offsets = [];
    readonly Dictionary<string, TextBox> entries = [];
    readonly List<(string id, ScrollViewer view)> scrolls = [];
    readonly FormDraft formEdits = new();
    bool finished, redrawPending, dropping, showDetails, showNotes, presetsOpen, filtersOpen;
    long visibleFormId;

    long FormId => state.TryGetValue("form-id", out var id) && id.TryGetInt64(out long value) ? value : 0;
    string localDialog = "", query = "", settingsQuery = "";
    int filter;
    double W => Width;
    double H => Height;
    bool Compact => W < 980 || H < 560;
    bool Narrow => W < 790;
    bool Short => H < 420;
    bool Dense => Compact || H < 660;
    double Gutter => Compact ? 12 : 24;
    double Side => Compact ? 144 : 192;
    double DetailWidth => Compact ? 252 : 300;
    string Page => S("page") is "" ? "library" : S("page");
    string Modal => S("dialog") is "" ? localDialog : S("dialog");
    bool Working => B("ready") && !B("loading") && Modal == "";
    string S(string key) => state.TryGetValue(key, out var v) ? v.ToString() : "";
    int N(string key) => int.TryParse(S(key), out var n) ? n : 0;
    bool B(string key) => state.TryGetValue(key, out var v) && v.ValueKind == JsonValueKind.True;
    IEnumerable<JsonElement> Rows(string key) => state.TryGetValue(key, out var v) &&
        v.ValueKind == JsonValueKind.Array ? v.EnumerateArray() : [];

    static readonly BitmapSource Logo = Artwork("crate.png");

    static BitmapSource Artwork(string name)
    {
        var resource = Application.GetResourceStream(new Uri("/DiveCrate;component/Assets/" + name, UriKind.Relative))
            ?? throw new IOException("找不到界面图标 " + name);
        using var stream = resource.Stream;
        var image = BitmapFrame.Create(stream, BitmapCreateOptions.None, BitmapCacheOption.OnLoad);
        image.Freeze();
        return image;
    }
    static Image Brand(double size) => new() { Source = Logo, Width = size, Height = size };

    public MainWindow(string[] args)
    {
        Title = "DiveCrate · 潜兵整备箱";
        Icon = Artwork("DiveCrate.ico");
        WindowStyle = WindowStyle.None;
        ResizeMode = ResizeMode.NoResize;
        UseLayoutRounding = true;
        WindowStartupLocation = WindowStartupLocation.CenterScreen;
        Background = Paint(ContentBg);
        Foreground = Paint(Ink);
        FontSize = 13;
        TextOptions.SetTextRenderingMode(this, TextRenderingMode.Grayscale);
        FontFamily = new FontFamily("Segoe UI, Microsoft YaHei UI");
#if DEBUG || DESKTOP_TESTS
        string? Arg(string key) => Array.IndexOf(args, key) is int i && i >= 0 && i + 1 < args.Length ? args[i + 1] : null;
        sample = Arg("--preview");
#if DESKTOP_TESTS
        verifyDirectory = sample == null ? null : Arg("--check-view");
#endif
        screenshot = sample is null ? null : Arg("--screenshot");
        compactSample = args.Contains("--compact");
#else
        sample = null;
        compactSample = false;
#endif
#if DESKTOP_TESTS
        checkEmptyLibrary=args is ["--check-empty-library"];
        if(checkEmptyLibrary && (File.Exists(Path.Combine(AppContext.BaseDirectory,"Data","DiveCrate.sqlite3")) ||
            Directory.Exists(Path.Combine(AppContext.BaseDirectory,"Data","Library")) ||
            !File.Exists(Path.Combine(AppContext.BaseDirectory,".isolated-smoke"))))
            throw new InvalidOperationException("此检查仅用于独立空目录。");
#endif
        if (UpdateTransaction.IsStartupProbe) IsEnabled = false;
        host.Start(sample, compactSample);
        try
        {
            Fit(true);
            presetsOpen = !Short;
            filtersOpen = H >= 480;
            state["loading"] = JsonSerializer.SerializeToElement(true);
            state["status"] = JsonSerializer.SerializeToElement("正在打开本地资料库…");
            RenderView();
        }
        catch
        {
            host.Dispose();
            throw;
        }
        SourceInitialized += (_, _) =>
        {
            if (PresentationSource.FromVisual(this) is HwndSource source) source.AddHook(WindowMessage);
        };
        Loaded += (_, _) => { Fit(false); host.Listen(Receive, Ended); };
        LocationChanged += (_, _) => { if (IsVisible) Fit(false); };
        Closing += (_, e) =>
        {
            if (waitingForCleanup) { e.Cancel = true; return; }
            if (!pendingProbe.IsCompleted || transferFinished != null && !stagingUpdate)
            {
                e.Cancel = true;
                CloseAfterCleanup();
                return;
            }
            if (finished) return;
            e.Cancel = true;
            if (applyRequested || stagingUpdate) return;
            if (Modal == "form" || B("loading"))
            {
                var key = Modal == "form" ? "dialog-warning" : "status";
                state[key] = JsonSerializer.SerializeToElement(Modal == "form" ? "请先完成或取消当前步骤。" : "请等当前操作完成后再关闭。");
                Refresh();
            }
            else Send("shutdown");
        };
        Closed += (_, _) => { updateCancellation?.Cancel(); host.Dispose(); };
        KeyDown += (_, e) =>
        {
            if (e.Key == Key.Escape && Modal is not ("" or "form")) { CloseDialog(); e.Handled = true; }
        };
        AllowDrop = true;
        PreviewDragOver += (_, e) =>
        {
            bool allow = Working && e.Data.GetDataPresent(DataFormats.FileDrop);
            e.Effects = allow ? DragDropEffects.Copy : DragDropEffects.None;
            e.Handled = true;
            if (dropping != allow) { dropping = allow; Refresh(); }
        };
        PreviewDragLeave += (_, e) =>
        {
            var point = e.GetPosition(this);
            if (!dropping || new Rect(0, 0, ActualWidth, ActualHeight).Contains(point)) return;
            dropping = false;
            Refresh();
        };
        PreviewDrop += (_, e) =>
        {
            dropping = false;
            Refresh();
            if (!Working) return;
            if (e.Data.GetData(DataFormats.FileDrop) is string[] { Length: > 0 } files)
            {
                if (!HandleUpdateDrop(files)) Send("import-files", (object)files);
                e.Handled = true;
            }
        };
    }

    internal static (int width, int height) FitSize(int x, int y, double scale)
    {
        int w = (int)(x / scale), h = (int)(y / scale);
        return (Math.Min(Math.Clamp(w * 3 / 5, 1100, 1240), Math.Max(1, w - 2 * Math.Clamp(w / 40, 8, 24))),
                Math.Min(Math.Clamp(h * 2 / 3, 660, 760), Math.Max(1, h - 2 * Math.Clamp(h / 30, 8, 24))));
    }
    void Fit(bool initial)
    {
        var handle = initial ? IntPtr.Zero : new WindowInteropHelper(this).Handle;
        var area = default(MonitorLayout.PixelRect);
        double scale = 1;
        bool actualMonitor = handle != IntPtr.Zero && MonitorLayout.TryGetWorkArea(handle, out area, out scale);
        var primary = SystemParameters.WorkArea;
        var (w, h) = sample != null ? (compactSample ? (760, 500) : (1152, 688)) :
            actualMonitor ? FitSize(area.Width, area.Height, scale) :
            FitSize((int)primary.Width, (int)primary.Height, 1);
        if (W == w && H == h) return;
        Width = w;
        Height = h;
        if (!initial)
        {
            if (actualMonitor) MonitorLayout.KeepInWorkArea(handle, area, w, h, scale);
            Refresh();
        }
    }

    IntPtr WindowMessage(IntPtr hwnd, int message, IntPtr wParam, IntPtr lParam, ref bool handled)
    {
        // WM_SETTINGCHANGE, WM_DISPLAYCHANGE and WM_DPICHANGED.
        if (message is 0x001A or 0x007E or 0x02E0 && IsVisible)
            Dispatcher.BeginInvoke(DispatcherPriority.Background, new Action(() => Fit(false)));
        return IntPtr.Zero;
    }
    void Ended(string? error)
    {
        finished = true;
        if (UpdateTransaction.IsStartupProbe) { Application.Current.Shutdown(1); return; }
        if (error == null)
        {
            if (applyRequested)
            {
                try { UpdateTransaction.StartApply(stagedVersion); }
                catch (Exception e)
                {
                    MessageBox.Show(this, e.Message + "\n更新没有开始，请重新打开 DiveCrate。", "更新未完成", MessageBoxButton.OK, MessageBoxImage.Warning);
                }
            }
            Close();
            return;
        }
        IsEnabled = true;
        state.Clear();
        state["status"] = JsonSerializer.SerializeToElement(error);
        state["setup-hint"] = state["status"];
        state["issue"] = JsonSerializer.SerializeToElement(true);
        localDialog = "";
        Refresh();
    }

    void Receive(JsonElement msg)
    {
        if (msg.S("type") == "pick") { Pick(msg); return; }
        if (msg.S("type") != "state" || !msg.TryGetProperty("data", out var data)) return;
        var previous = (Page, S("selected-id"), Modal, S("dialog-title"), FormId);
        bool changed = false;
        foreach (var p in data.EnumerateObject())
        {
            if (state.TryGetValue(p.Name, out var old) && old.GetRawText() == p.Value.GetRawText()) continue;
            state[p.Name] = p.Value;
            changed = true;
        }
        if (previous.Modal != Modal || previous.FormId != FormId) formEdits.Reset();
        else if (data.TryGetProperty("form-rows", out _))
            formEdits.Acknowledge(sample != null ? int.MaxValue : data.N("form-edits"));
        if (data.TryGetProperty("show-details", out var show) && (sample == null || show.ValueKind == JsonValueKind.True)) showDetails = B("show-details");
        if (sample == null && data.TryGetProperty("manager-catalog", out var catalog)) ReceiveCatalog(catalog);
        if (!changed) return;
        if (data.TryGetProperty("filter", out _)) filter = N("filter");
        if (data.TryGetProperty("query", out _)) query = S("query");
        if (data.TryGetProperty("settings-query", out _)) settingsQuery = S("settings-query");
        if (previous.Page != Page) ResetScroll("tools");
        if (previous.Item2 != S("selected-id")) ResetScroll("detail");
        if (previous.Modal != Modal || previous.Item4 != S("dialog-title")) ResetScroll("form-body:" + S("dialog-title"));
        Refresh();
        if (sample == null && !B("loading") && S("app-version") != "") StartUpdateSession();
#if DESKTOP_TESTS
        if (checkEmptyLibrary && !takingShot) { takingShot=true; _=VerifyEmptyLibrary(); }
        if (verifyDirectory != null && !takingShot && B("ready"))
        {
            takingShot=true;
            _=VerifyPreview(verifyDirectory);
        }
#endif
#if DEBUG || DESKTOP_TESTS
        if (screenshot != null && !takingShot && (B("ready") || !B("loading")))
        {
            takingShot = true;
            _ = Capture(screenshot);
        }
#endif
    }
#if DEBUG || DESKTOP_TESTS
    async Task Capture(string file)
    {
        await Task.Delay(650);
        SaveView(file);
        Send("shutdown");
    }
    void SaveView(string file)
    {
        var output = new RenderTargetBitmap((int)W, (int)H, 96, 96, PixelFormats.Pbgra32);
        output.Render((Visual)Content);
        var encoder = new PngBitmapEncoder();
        encoder.Frames.Add(BitmapFrame.Create(output));
        using var stream = File.Open(file, FileMode.CreateNew, FileAccess.Write);
        encoder.Save(stream);
    }
#endif

    void Pick(JsonElement msg)
    {
        string title = msg.S("title"), kind = msg.S("kind");
        try
        {
            string[] paths;
            if (kind == "folder")
            {
                var dialog = new OpenFolderDialog { Title = title };
                paths = dialog.ShowDialog(this) == true ? [dialog.FolderName] : [];
            }
            else if (kind is "packages" or "arsenal")
            {
                var dialog = new OpenFileDialog
                {
                    Title = title,
                    Multiselect = kind == "packages",
                    CheckFileExists = true,
                    Filter = kind == "packages" ? "MOD 压缩包|*.zip;*.7z;*.rar" : "Arsenal 预设|*.json"
                };
                paths = dialog.ShowDialog(this) == true ? dialog.FileNames : [];
            }
            else throw new InvalidOperationException("未知的文件类型");

            if (paths.Any(path => !Path.IsPathFullyQualified(path)))
                throw new IOException("请选择本机文件。");
            Send("picked", (object)paths);
        }
        catch (Exception e) { Send("picked", Array.Empty<string>(), e.Message); }
    }

    void Send(string name, params object[] args)
    {
        if (name.StartsWith("form-", StringComparison.Ordinal) && sample == null)
        {
            // A queued input from the previous screen must never accept its successor.
            if (visibleFormId == 0 || visibleFormId != FormId || Modal != "form") return;

        }
        if (name == "form-filter" && args is [string queryText])
        {
            state["form-query"] = JsonSerializer.SerializeToElement(queryText);
            ResetScroll("form-body:" + S("dialog-title"));
        }
        if (name == "form-change" && args is [string key, string value]) formEdits.Edit(key, value);
        if (sample == null && name.StartsWith("form-", StringComparison.Ordinal))
            host.Send(name, [visibleFormId, .. args]);
        else host.Send(name, args);
    }
    void Act(string key, string arg = "")
    {
        localDialog = "";
        Send("action", key, arg);
        Refresh();
    }
    void ShowDialogPanel(string name) { localDialog = name; Refresh(); }
    void CloseDialog()
    {
        if (sample != null && S("dialog") != "") Send("form-finish", false);
        localDialog = "";
        Refresh();
    }
    void Refresh()
    {
        if (redrawPending) return;
        redrawPending = true;
        Dispatcher.BeginInvoke(DispatcherPriority.Background, new Action(() => { redrawPending = false; RenderView(); }));
    }
    void ResetScroll(string id)
    {
        offsets.Remove(id);
        scrolls.RemoveAll(row => row.id == id);
    }
    void RenderView()
    {
        foreach (var (id, view) in scrolls) offsets[id] = new Vector(view.HorizontalOffset, view.VerticalOffset);
        scrolls.Clear();
        var active = entries.FirstOrDefault(p => p.Value.IsKeyboardFocusWithin);
        var selection = (active.Value?.SelectionStart ?? 0, active.Value?.SelectionLength ?? 0);
        entries.Clear();

        visibleFormId = Modal == "form" ? FormId : 0;
        var surface = ShellView();
        var layers = new Grid { Background = Paint(ContentBg), ClipToBounds = true, Children = { surface } };
        if (Modal != "")
        {
            surface.IsEnabled = false;
            var dialog = DialogContent(Modal);
            dialog.HorizontalAlignment = HorizontalAlignment.Center;
            dialog.VerticalAlignment = VerticalAlignment.Center;
            layers.Children.Add(Box(dialog, "#AA05080C"));
        }
        else if (dropping || (B("loading") && S("deployment-progress") != ""))
            layers.Children.Add(ProgressPanel());
        layers.Children.Add(CaptionButtons());
        Content = layers;
        if (active.Key != null && entries.TryGetValue(active.Key, out var field) && field.IsEnabled)
        {
            void RestoreInput()
            {
                if (!ReferenceEquals(Content, layers) || !field.IsEnabled) return;
                field.Focus();
                int start = Math.Min(selection.Item1, field.Text.Length);
                field.Select(start, Math.Min(selection.Item2, field.Text.Length - start));
            }
            if (field.IsLoaded) RestoreInput();
            else field.Loaded += (_, _) => RestoreInput();
        }
    }
}
