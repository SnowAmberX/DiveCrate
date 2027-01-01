
namespace DiveCrate;

internal sealed partial class MainWindow
{
    static readonly string[] pages = ["library", "check", "settings", "migration", "storage"];
    static readonly string[] labels = ["模组库", "兼容性检查", "MOD 设置", "迁移预设", "资料库"];
    int Tab => Math.Max(Array.IndexOf(pages, Page), 0);
    Control Drag(Control child)
    {
        var area = Box(child, Clear);
        area.MouseLeftButtonDown += (_, e) =>
        {
            if (Modal != "" || e.ButtonState != MouseButtonState.Pressed) return;
            DragMove();
            e.Handled = true;
        };
        return area;
    }
    Control CaptionButtons()
    {
        var min = Sized(Btn("−", () => WindowState = WindowState.Minimized, quiet: true, size: 17), 34, 32);
        var close = Sized(Btn("×", Close, quiet: true, size: 19), 34, 32);
        min.Padding = close.Padding = new Thickness(0);
        AutomationProperties.SetName(min, "最小化窗口");
        AutomationProperties.SetName(close, "关闭窗口");
        var controls = Across(4, min, close);
        controls.HorizontalAlignment = HorizontalAlignment.Right; controls.VerticalAlignment = VerticalAlignment.Top;
        controls.Margin = new Thickness(0, 8, 10, 0);
        return controls;
    }
    Control ShellView()
    {
        var status = T(S("status"), 12, B("issue") ? Gold : Dim);
        Control footer = status;
#if DEBUG || DESKTOP_TESTS
        if (sample != null)
            footer = Cells("78,*", 10, Sized(Btn("界面示例", () => Send("preview-scene"), size: 12), 78, 25), status);
#endif
        var bar = Box(footer, Shell, new Thickness(15, 0, 15, 0));
        Control main;
        if (!B("ready")) main = Bands("36,*", 0, Drag(Empty()), Setup());
        else
        {
            Control content = Page != "library" ? ToolPage() : Narrow ? showDetails ? Details() : Library()
                : Cells($"*,{DetailWidth}", 0, Library(), Details());
            main = Bands(Compact ? "42,*" : "56,*", 0, Navigation(), content);
        }
        var middle = Cells($"{Side},*", 0, Sidebar(), main);
        middle.IsEnabled = !finished && !B("loading");
        return Bands(Compact ? "*,28" : "*,36", 0, middle, bar);
    }
    Control Navigation()
    {
        var iconOnly = W < 980;
        var tabs = new Grid { Columns = "*,*,*,*,*" };
        for (int i = 0; i < 5; i++)
        {
            int index = i;
            var active = Tab == i;
            string hint = i switch { 3 when B("arsenal-found") => "已找到 Arsenal 数据", 4 when N("pending-count") > 0 => $"{N("pending-count")} 项待核对", _ => "" };
            var row = Across(5, Glyph(symbols[i], active ? DarkInk : Ink, iconOnly ? 18 : 15));
            if (!iconOnly) row.Children.Add(T(labels[i], Compact ? 11 : 12, active ? DarkInk : Ink, active));
            if (hint != "") row.Children.Add(Dot(active ? "#624817" : Gold, 5));
            var button = Hit(row, labels[i], () => Act("page", pages[index]), active ? Gold : Clear, active ? Gold : Surface);
            if (iconOnly || hint != "") button.ToolTip = labels[i] + (hint == "" ? "" : " · " + hint);
            tabs.PlaceColumn(button, i);
        }
        var strip = Sized(Box(tabs, Shell, new Thickness(3)), Math.Max(0, Math.Min(iconOnly ? 316 : Compact ? 526 : 626, W - Side - 90)), Compact ? 34 : 36);
        strip.VerticalAlignment = VerticalAlignment.Center;
        return Cells("*,Auto,84", 0, Drag(Empty()), strip, Empty());
    }
    Control Sidebar()
    {
        bool roles = Rows("loader-tabs").Any();
        int line = Dense ? H < 496 ? 27 : H < 520 && roles ? 28 : 30 : roles && H < 710 ? 37 : 40;
        int pad = Compact ? 8 : 16;
        var wordmark = T("DiveCrate", Compact ? 16 : 20, Ink, true);
        wordmark.FontWeight = FontWeights.Black;

        var title = Stack(1, wordmark);
        if (!Short) title.Children.Add(T("潜兵整备箱", 11, Dim));
        title.VerticalAlignment = VerticalAlignment.Center;
        var brand = Sized(Cells("Auto,*", 9, Brand(Compact ? 29 : 36), title), h: Short ? 30 : Compact ? 42 : 49);
        brand.Margin = new Thickness(Compact ? 10 : 15, Short ? 5 : Compact ? 10 : 14, 0, Compact ? 5 : 10);
        var groups = Stack(Short ? 0 : Dense ? 4 : 12);
        groups.Margin = new Thickness(pad, 0, pad, Dense ? 4 : 12);
        Button Left(string name, Action click, string tail = "", bool selected = false, bool subtle = false, int height = 0)
        {
            var ink = selected ? Gold : subtle ? Dim : Ink;
            var content = Cells("*,Auto", 4, T(name, 13, ink, selected), T(tail, 11, selected ? Gold : Dim, selected));
            var b = FillButton(Hit(content, name, click, selected && !subtle ? Surface : Clear));
            b.Height = height > 0 ? height : line; b.Padding = new Thickness(10, 0, 10, 0);
            if (selected && !subtle) b.Radius = new CornerRadius(0);
            return b;
        }
        Button Section(string name, bool expanded, Action click)
        {
            var heading = FillButton(Hit(Cells("*,14", 0, T(name, 12, Dim), Glyph(expanded ? "M5 8 L10 13 L15 8" : "M8 5 L13 10 L8 15", Dim, 12, 2)), name, click));
            heading.Padding = new Thickness(10, 0, 10, 0); heading.Height = Dense ? 24 : 32;
            return heading;
        }
        if (B("ready") && Page == "library")
        {
            var list = Stack(Compact ? 2 : 4, Section("预设", presetsOpen, () => { presetsOpen = !presetsOpen; Refresh(); }));
            if (presetsOpen)
            {
                foreach (var p in Rows("presets")) list.Children.Add(Left(p.S("name"), () => Send("pick-profile", p.S("id")), p.S("count"), p.B("active")));
                list.Children.Add(Left("管理预设", () => ShowDialogPanel("profiles"), subtle: true, height: Math.Min(32, line)));
            }
            groups.Children.Add(list);
            string[] names = ["全部 MOD", "已启用", "未启用"];
            var filters = Stack(Compact ? 2 : 4, Section(!filtersOpen && filter is 1 or 2 ? "筛选 · " + names[filter] : "筛选",
                filtersOpen, () => { filtersOpen = !filtersOpen; Refresh(); }));
            if (filtersOpen)
            {
                int[] counts = [N("total"), N("enabled-total"), N("total") - N("enabled-total")];
                for (int i = 0; i < 3; i++)
                {
                    int ix = i;
                    filters.Children.Add(Left(names[i], () => Filter(query, ix), counts[i].ToString(), i == filter, true));
                }
            }
            groups.Children.Add(filters);
        }
        else if (B("ready") && N("total") > 0)
        {
            var info = Stack(Compact ? 8 : 12, T("当前预设", 12, Dim), T(S("active-name"), Compact ? 16 : 18, Ink, true));
            if (!Short)
            {
                info.Children.Add(Cells("*,Auto", 4, T("已启用", 12, Dim), T($"{N("enabled-total")} / {N("total")}", 14, Ink, true)));
                info.Children.Add(Meter((double)N("enabled-total") / N("total"), 0, 4));
            }
            groups.Children.Add(Box(info, PanelBg, new Thickness(Compact ? 12 : 16)));
        }
        var footer = Stack(Dense ? 4 : 8);
        footer.Margin = new Thickness(pad, 0, pad, Dense ? 6 : 12);
        if (B("ready")) footer.Children.Add(Loader());
        var about = Hit(T(UpdateBadge ? "查看更新" : "关于 DiveCrate", Compact ? 10 : 12, UpdateBadge ? Gold : Dim),
            UpdateBadge ? "查看更新" : "关于 DiveCrate", () =>
            {
                if (UpdateBadge) ShowDialogPanel("updates");
                else ShowDialogPanel("about");
            });
        var settings = Hit(T("管理器设置", Compact ? 10 : 12, Dim), "管理器设置", () => Act("app-settings"));
        settings.HorizontalContentAlignment = HorizontalAlignment.Left;
        settings.Padding = new Thickness(Compact ? 2 : 5, 0, 0, 0);
        footer.Children.Add(Sized<Control>(B("ready") ? Cells(Compact ? "*,69" : "*,84", 4, settings, about) : about, h: Dense ? 28 : 32));
        return Box(Bands("Auto,*,Auto", 0, Drag(brand), Scroll("side", groups), footer), Shell);
    }
    Control Loader()
    {
        var installed = B("has-loader"); var enabled = B("loader-enabled");
        var tabs = Rows("loader-tabs").Select(v => v.ToString()).ToArray();
        bool roles = tabs.Length > 0;
        var choices = roles ? tabs : ["MDL3", "停用"];
        int current = roles ? N("loader-index") : enabled ? 0 : 1;
        int line = Dense ? 21 : 29;
        var head = FillButton(Hit(Cells("*,Auto", 2, T("主加载器", Dense ? 12 : 14, Ink, true),
            installed ? Glyph("M10 2A8 8 0 1 1 9.99 2ZM10 9V14M10 6V7", Dim, 15) : T("未导入", 11, Dim)),
            "管理主加载器", () => Act("loader")));
        head.Padding = new Thickness(4, 0, 4, 0);
        var body = Stack(0, Sized(head, h: Dense ? 23 : 31));
        if (!installed) body.Children.Add(Sized(Btn("导入主加载器", () => Act("loader"), size: Dense ? 12 : 13), h: Dense ? 27 : 34));
        else
        {
            var buttons = choices.Select((c, i) => (Control)Hit(T(c, roles ? 11 : 12, current == i ? DarkInk : Ink, current == i), c,
                () => Act("loader-select", c), current == i ? Gold : Clear, current == i ? Gold : Surface)).ToArray();
            var strip = Box(Cells(string.Join(",", choices.Select(_ => "*")), 0, buttons), Surface, new Thickness(2));
            strip.Margin = new Thickness(roles ? -4 : 0, 0, roles ? -4 : 0, Dense ? 4 : 6);
            body.Children.Add(Sized(strip, h: Dense ? 27 : 34));
            if (roles)
            {
                foreach (var key in new[] { "primary", "assist" })
                {
                    bool main = key == "primary";
                    var title = S("loader-" + key);
                    var row = FillButton(Hit(Cells("*,Auto", 2, T(title, 12, main ? Gold : "#a2cbe4"), T(S($"loader-{key}-note"), 11, Dim)),
                        title, () => { showDetails = true; if (Page != "library") Act("page", "library"); Act("loader-info", main ? "main" : "assist"); }));
                    row.IsEnabled = main ? enabled : title != "";
                    body.Children.Add(Sized(row, h: line));
                }
            }
            else
            {
                var name = FillButton(Hit(T(S("loader-name"), Dense ? 11 : 12, enabled ? Gold : Dim), S("loader-name"), () =>
                {
                    if (Page != "library") Act("page", "library");
                    Inspect(S("loader-id"));
                }));
                body.Children.Add(Sized(name, h: line));
            }
        }
        var hint = Sized(T("所有预设共用", 11, Dim), h: Dense ? 15 : 22);
        hint.Margin = new Thickness(4, installed ? 0 : line / 2, 0, installed ? 0 : line - line / 2);
        body.Children.Add(hint);
        return body;
    }
    Control Setup()
    {
        var setup = Stack(Compact ? 7 : 10);
        setup.Width = Math.Max(1, Math.Min(W - Side - 28, 435));
        setup.VerticalAlignment = VerticalAlignment.Center;
        setup.HorizontalAlignment = HorizontalAlignment.Center;
        if (H >= 370) setup.Children.Add(Centered(Brand(58)));
        setup.Children.Add(Sized(T("选择资料库", Compact ? 21 : 26, Ink, true), h: 36));
        setup.Children.Add(T(S("setup-hint"), 13, Dim, false, true));
        setup.Children.Add(Sized(Cells("*,*", 8, Btn("打开已有资料库", () => Act("open"), true), Btn("新建资料库", () => Act("create"))), h: 36));
        if (B("can-default")) setup.Children.Add(Sized(Btn("使用程序旁的 Data", () => Act("default")), h: 36));
        return Scroll("setup", setup);
    }
    Control ProgressPanel()
    {
        var body = Stack(10);
        if (dropping)
        {
            body.Children.Add(Glyph("M10 1 V12 M5 7 L10 12 L15 7 M2 12 V18 H18 V12", Gold, 32));
            body.Children.Add(Centered(T("松开以检查 MOD", 19, Ink, true)));
            body.Children.Add(Centered(T("核对内容后再导入资料库", 13, Dim)));
        }
        else
        {
            body.Children.Add(T(S("deployment-progress"), 18, Ink, true));
            if (S("deployment-count") != "") body.Children.Add(T(S("deployment-count"), 17, Gold, true));
            body.Children.Add(new ProgressBar { Height = 4, IsIndeterminate = true, Foreground = Paint(Gold) });
        }
        return Box(Centered(Sized(Box(body, "#1f252c", new Thickness(24)), Math.Min(W - 24, dropping ? 350 : 404))), "#aa05080c");
    }
}
