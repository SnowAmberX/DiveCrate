using Shape = System.Windows.Shapes.Path;

namespace DiveCrate;

internal sealed partial class MainWindow
{
    void Filter(string text, int index)
    {
        query = text;
        filter = index;
        ResetScroll("modules");
        Send("filter-changed", text, index);
        Refresh();
    }
    void Inspect(string id)
    {
        showDetails = true;
        Send("pick-mod", id);
        if (Narrow) Refresh();
    }

    Control Library()
    {
        double width = W - Side - (Narrow ? 0 : DetailWidth);
        bool any = N("total") > 0;
        var header = Stack(Compact ? 4 : 8);
        header.Margin = new Thickness(Gutter, Compact ? 4 : 12, Gutter, Compact ? 4 : 8);
        var name = Stack(4, T(S("active-name"), Compact ? 20 : 28, Ink, true));
        name.VerticalAlignment = VerticalAlignment.Center;
        if (S("last-deployed") != "") name.Children.Add(T("上次部署 · " + S("last-deployed"), Compact ? 12 : 13, Dim));
        var metrics = Across(Compact ? 4 : 12, Metric("enabled-total", "已启用", ""),
            Metric("changed-mods", S("deployment-state") == "different" && N("changed-mods") > 0 ? "待部署" : "有改动", "deployment-changes"),
            Metric("overlap-count", "重叠", "show-conflicts"));
        Control heading = !Compact && width >= 600 ? Cells("44,*,Auto", 12, Mark(5, 44), Drag(name), metrics)
            : Cells("*,Auto", Compact ? 4 : 12, Drag(name), metrics);
        header.Children.Add(Sized(heading, h: Compact ? 48 : 64));
        string deployment = S("deployment-state");
        bool review = deployment is "pending" or "blocked" or "migrationReview";
        var message = S("deployment-label") + (deployment == "unbound" && !Compact ? " · 首次部署会自动查找 Steam 游戏目录" : "");
        var stateRow = Cells("6,*,Auto", 8, Dot(deployment switch { "matchesRecord" => Mint, "empty" => Dim, _ => Gold }),
            T(message, Compact ? 12 : 13, review || deployment is "emptyWithDeployment" or "unbound" or "recordOnly" ? Gold : Dim),
            review ? Btn(deployment == "pending" ? "处理" : deployment == "blocked" ? "查看问题" : "核对差异", () =>
            {
                if (deployment == "migrationReview") Act("review-migration"); else Act("page", deployment == "pending" ? "storage" : "check");
            }, quiet: true) : Empty());
        header.Children.Add(Sized(stateRow, h: Compact ? 24 : 28));
        if (any)
        {
            var sort = Btn(B("alphabetical") ? "按名称" : "加载顺序", () => Send("sort-changed"), quiet: true);
            sort.Padding = new Thickness(0);
            AutomationProperties.SetName(sort, "切换 MOD 的名称排序");
            header.Children.Add(Sized(Cells(W < 650 ? "*,72,104" : "*,80,104", 8,
                Search("query", query, "搜索 MOD", s => Filter(s, filter)), sort,
                Btn("+  导入 MOD", () => ShowDialogPanel("import"))), h: Compact ? 32 : 36));
        }
        var list = Stack(0);
        foreach (var item in Rows("modules")) list.Children.Add(ModuleRow(item));
        Control content = list.Children.Count == 0 ? EmptyList(any) : list;
        var colTitle = T("MOD 名称", 12, Dim); colTitle.Margin = new Thickness(10, 0, 0, 0);
        var columns = Cells(W < 650 ? "25,38,*,0,62" : "25,38,*,57,62", 6, T("序", 12, Dim),
            Centered(T("启用", 12, Dim)), colTitle, W < 650 ? Empty() : T(Rows("loader-tabs").Any() ? "启动方式" : "文件", 12, Dim),
            Centered(T("排序", 12, Dim)));
        columns.Height = any ? Short ? 24 : Compact ? 28 : 32 : 0;
        columns.Margin = new Thickness(Gutter, 0, Gutter, 0);
        return Bands("Auto,Auto,*,Auto", 0, header, columns, Scroll("modules", content), Deployment(width, any));
    }

    Control Metric(string key, string label, string action)
    {
        int count = N(key);
        bool enabled = action != "" && count > 0;
        var number = Centered(T(count.ToString(), Compact ? 21 : 32, key == "changed-mods" && count > 0 ? Gold : Ink, true));
        var metric = Hit(Stack(2, number, Centered(T(label + (enabled ? "  ›" : ""), 12, Dim))), label + " " + count, () => Act(action));
        metric.IsEnabled = enabled;
        return Sized(metric, Compact ? 64 : 88);
    }

    Control ModuleRow(JsonElement item)
    {
        var id = item.S("id"); var title = item.S("name");
        bool selected = item.B("selected"), enabled = item.B("enabled");
        var name = FillButton(Hit(T(title, 14, selected ? Gold : Ink, selected), "查看 " + title, () => Inspect(id), Clear, Clear));
        name.Padding = new Thickness(10, 0, 0, 0);
        Button Arrow(bool down)
        {
            bool can = item.B(down ? "down" : "up");
            var arrow = Hit(Glyph(down ? "M10 4 V16 M4 10 L10 16 L16 10" : "M10 16 V4 M4 10 L10 4 L16 10",
                can ? Dim : "#475563", 12, 2), (down ? "下移 " : "上移 ") + title, () => Send("move-mod", id, down ? 1 : -1));
            arrow.IsEnabled = can;
            return arrow;
        }
        var meta = item.S("meta");
        var row = Cells(W < 650 ? "25,38,*,0,28,28" : "25,38,*,57,28,28", 6, T(item.S("number"), 12, selected ? Gold : Dim),
            Switch(enabled, () => Send("toggle-mod", id, !enabled), (enabled ? "停用 " : "启用 ") + title), name,
            W < 650 ? Empty() : T(meta, 12, meta == "Chef 协助" ? "#a2cbe4" : meta == "未匹配" ? Gold : Dim), Arrow(false), Arrow(true));
        row.Margin = new Thickness(Gutter, 0, Gutter, 0);
        var bg = Box(Empty(), selected ? Tint : Clear);
        bg.Margin = new Thickness(Gutter / 2, 2, Gutter / 2, 2);
        var panel = new Grid { Height = Compact ? 40 : 48, Background = Paint(Clear), Children = { bg, row } };
        panel.MouseEnter += (_, _) => bg.Background = Paint(selected ? Tint : Surface);
        panel.MouseLeave += (_, _) => bg.Background = Paint(selected ? Tint : Clear);
        panel.MouseLeftButtonDown += (_, e) =>
        {
            for (var child = e.OriginalSource as DependencyObject; child != null;
                 child = child is Visual ? VisualTreeHelper.GetParent(child) : LogicalTreeHelper.GetParent(child))
                if (child is Button) return;
            Inspect(id);
        };
        return panel;
    }
    Control EmptyList(bool any)
    {
        var body = Stack(Short ? 4 : 10, Centered(Sized(T(any ? "没有匹配的 MOD" : "这里还没有 MOD", 13, Ink, true), h: 24)));
        body.Margin = new Thickness(Short ? 8 : 24);
        if (!any && !Short) body.Children.Add(Centered(T("可以拖入压缩包，也可以带上原来的预设。", 13, Dim)));
        var buttons = Across(7, Btn(any ? "清除搜索与筛选" : "导入 MOD", () =>
        {
            if (any) Filter("", 0); else ShowDialogPanel("import");
        }, !any));
        if (!any) buttons.Children.Add(Btn(B("arsenal-found") ? "迁入上次使用的预设" : "从 Arsenal 迁入", () =>
        {
            if (B("arsenal-found")) Act("arsenal-last"); else Act("page", "migration");
        }));
        body.Children.Add(Centered(Sized(buttons, h: 36)));
        return body;
    }
    Control Deployment(double width, bool any)
    {
        bool split = width < 418 && any, tight = width < 520 && !split;
        bool choose = !B("can-export") && !B("can-launch") && S("deployment-state") == "unbound";
        bool pending = B("settings-pending"), setup = pending || choose;
        int ht = Compact ? 32 : 40;
        var left = Across(4);
        Button Command(string label, string symbol, Action action, bool primary = false, bool quiet = false)
        {
            string ink = primary ? DarkInk : quiet ? Dim : Ink;
            var row = Across(6);
            if (symbol != "") row.Children.Add(Glyph(symbol, ink, 16));
            row.Children.Add(T(label, !quiet && !Compact ? 14 : 13, ink, primary));
            var control = Hit(row, label, action, primary ? Gold : quiet ? Clear : "#222a34", primary ? "#ffdf89" : Surface);
            if (quiet) control.Padding = new Thickness(10, 0, 10, 0);
            return control;
        }
        if (any)
        {
            var export = Command("预览导出", tight ? "" : "M10 13V2 M5 7L10 2L15 7 M3 10V17H17V10", () => Act("export"), quiet: true);
            export.IsEnabled = B("can-export");
            left.Children.Add(export);
        }
        if (any || B("can-clear-deployment"))
        {
            var clear = Command("清除部署", tight ? "" : "M2 12L12 2L18 8L9 17H7Z M6 8L12 14 M9 17H18", () => Act("clear-deploy"), quiet: true);
            clear.IsEnabled = B("can-clear-deployment");
            left.Children.Add(clear);
        }
        var right = Across(Compact ? 6 : 10);
        if (any || setup || B("can-launch"))
        {
            var go = Command(pending ? "核对 MOD 设置" : B("can-launch") ? "启动游戏" : choose ? "选择游戏目录" : "部署并启动",
                setup ? "" : "M5 3L17 10L5 17Z", () =>
                {
                    if (pending) Act("page", "settings");
                    else Act(B("can-launch") ? "launch" : B("can-export") ? "deploy-launch" : "game-target");
                }, setup || (B("can-launch") && !B("can-export")));
            go.IsEnabled = setup || B("can-launch") || B("can-export");
            right.Children.Add(Sized(go, Compact ? 116 : 132, ht));
        }
        if (any)
        {
            var deploy = Command("仅部署", "M10 2V13 M5 8L10 13L15 8 M2 12V17H18V12", () => Act("deploy"), !setup);
            deploy.IsEnabled = B("can-export"); right.Children.Add(Sized(deploy, Compact ? 102 : 120, ht));
        }
        left.Height = split ? 32 : ht;
        right.HorizontalAlignment = HorizontalAlignment.Right;
        Control layout = split ? Bands("32,32", 4, left, right) : Cells("*,Auto", 0, left, right);
        layout.Margin = new Thickness(Compact ? 0 : 14, Compact ? 4 : 12, Compact ? 8 : 24, Compact ? 4 : 12);
        return layout;
    }
}
