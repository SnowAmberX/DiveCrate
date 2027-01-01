using System.Windows.Documents;
using Shape = System.Windows.Shapes.Path;

namespace DiveCrate;

internal sealed partial class MainWindow
{
    Control Details()
    {
        var id = S("selected-id");
        bool selected = id != "";
        int pad = Compact ? 16 : 24;
        var list = Stack(Compact ? 8 : 12);
        list.Margin = new Thickness(pad, 0, pad, pad);
        if (selected)
        {
            var controls = Cells(Compact ? "32,*,80,80" : "40,*,88,88", 8, Mark(0, Compact ? 32 : 40), Empty(),
                Btn("改显示名", () => Act("rename-mod", id)), Btn("管理版本", () => Act("versions", id)));
            list.Children.Add(Sized(controls, h: Compact ? 32 : 40));
        }
        var title = T(S("detail-name"), Compact ? 18 : 22, Ink, true, true);
        title.Margin = new Thickness(0, Compact ? 0 : 3, 0, 0);
        list.Children.Add(title);
        if (selected)
        {
            var stats = Cells("*,Auto", 4, T(S("detail-stats"), 13, Dim),
                B("detail-overlap") ? Btn("查看重叠  ›", () => Act("show-conflicts", id), quiet: true) : Empty());
            list.Children.Add(Sized(stats, h: 28));
        }
        if (S("detail-description") != "") list.Children.Add(T(S("detail-description"), 13, "#bec8d4", false, true));
        if (selected || S("detail-build") != "")
        {
            var update = Btn("检查更新", () => Act("mod-updates", id), quiet: true);
            list.Children.Add(Cells("*,Auto", 8, T(S("detail-build"), 12, Dim, false, true),
                selected ? Sized(update, Compact ? 80 : 88, 32) : Empty()));
        }
        bool mdl = S("detail-loader-tab") == "MDL3", active = B("detail-loader-active");
        if (S("detail-loader-tab") != "")
        {
            var assist = S("detail-loader-tab") == "Chef" && S("loader-assist") != "";
            list.Children.Add(Sized(T(active ? "当前主加载器" : assist ? "协助中" : "未设为主用", 13, active ? Gold : assist ? "#a2cbe4" : Dim), h: 22));
        }
        if (selected && Rows("options").Any())
        {
            var heading = Stack(4, T("可选内容", 16, Ink, true), T("所有预设共用", 12, Dim));
            var toggle = Hit(T(showNotes ? "收起说明" : "显示说明", 13, Dim), "显示或收起说明", () => { showNotes = !showNotes; Refresh(); });
            toggle.Padding = new Thickness(10, 0, 10, 0);
            var headingRow = Cells("*,Auto", 8, heading, toggle); headingRow.Margin = new Thickness(0, 8, 0, 0);
            list.Children.Add(headingRow);
        }
        else if (selected) list.Children.Add(Sized(T("没有可选内容", 13, Dim), h: 32));
        foreach (var option in Rows("options"))
        {
            int index = option.N("index");
            bool required = mdl && active && index == 0;
            bool overlap = option.B("conflict-mark");
            var toggle = Option(option.S("name") + (required ? " · 必需" : ""), option.B("on"),
                () => Send("toggle-option", id, index), required, overlap);
            var group = Stack(3, toggle);
            if (showNotes && (option.S("note") != "" || overlap))
            {
                var note = T((overlap ? "涉及重叠  " : "") + option.S("note"), 13, Dim, false, true);
                note.Margin = new Thickness(40, 0, 0, 0);
                group.Children.Add(note);
            }
            var variants = option.Strings("variants");
            if (variants.Length > 0)
            {
                var select = Choice(variants, option.N("variant"), i => Send("pick-variant", id, index, i));
                select.IsEnabled = option.B("on");
                group.Children.Add(select);
            }
            if (option.B("conflict-jump")) group.Loaded += (_, _) => Dispatcher.BeginInvoke(new Action(() => group.BringIntoView()));
            list.Children.Add(group);
        }
        if (S("detail-notes") != "") list.Children.Add(T(S("detail-notes"), 13, Dim, false, true));
        if (B("detail-member")) list.Children.Add(Sized(Btn("从本预设移出", () => Act("remove-member", id), quiet: true), h: 34));
        if (S("detail-changes") != "")
        {
            var changes = Cells("*,16", 8, T(S("detail-changes"), 13, "#ffda82", false, true), T("›", 15, "#ffda82"));
            var button = FillButton(Hit(changes, "查看这个 MOD 的部署差异", () => Act("deployment-changes", id), Shell));
            button.Padding = new Thickness(12, 8, 12, 8); button.MinHeight = 36;
            list.Children.Add(button);
        }
        Control top = Drag(Empty());
        if (Narrow)
        {
            var back = Btn("‹ 返回", () => { showDetails = false; Refresh(); }, quiet: true);
            top = Cells("68,*", 8, back, top); top.Margin = new Thickness(12, 0, 12, 0);
        }
        var body = new Grid { Background = Paint(PanelBg), ClipToBounds = true };
        if (selected)
        {
            body.Children.Add(new Border
            {
                Height = Compact ? 108 : 144,
                VerticalAlignment = VerticalAlignment.Top,
                Background = new LinearGradientBrush
                {
                    StartPoint = new Point(0, 0),
                    EndPoint = new Point(0, 1),
                    GradientStops = new GradientStopCollection { new GradientStop((Color)ColorConverter.ConvertFromString("#13ffcf5b"), 0), new GradientStop((Color)ColorConverter.ConvertFromString("#00ffcf5b"), 1) }
                }
            });
            body.Children.Add(new Shape
            {
                Width = 128,
                Height = 88,
                VerticalAlignment = VerticalAlignment.Top,
                HorizontalAlignment = HorizontalAlignment.Right,
                Data = Geometry.Parse("M0 0 L84 84 H128 V0 Z"),
                Fill = Paint("#0cffd05b")
            });
        }
        body.Children.Add(Bands(Narrow ? "40,*" : Compact ? "16,*" : "24,*", 0, top, Scroll("detail", list)));
        return body;
    }
    static Control Meter(double share, double other, int height)
    {
        share = Math.Clamp(share, 0, 1);
        other = Math.Clamp(other, 0, 1 - share);
        var grid = Cells("*,*,*", 0, Box(Empty(), Gold), Box(Empty(), "#84add9"), Box(Empty(), "#394551"));
        grid.ColumnDefinitions[0].Width = new GridLength(share, GridUnitType.Star);
        grid.ColumnDefinitions[1].Width = new GridLength(other, GridUnitType.Star);
        grid.ColumnDefinitions[2].Width = new GridLength(1 - share - other, GridUnitType.Star);
        return Sized(grid, h: height);
    }
    Control StorageMeter()
    {
        if (!state.TryGetValue("volume-usage", out var v)) return Empty();
        bool available = v.B("available");
        double Fraction(string key) => v.TryGetProperty(key, out var n) && n.ValueKind == JsonValueKind.Number ? n.GetDouble() : 0;
        double library = Fraction("library-share"), other = Fraction("other-share");
        var body = Stack(8, Sized(Cells("*,Auto,88", 8, T(v.S("summary"), 13, Dim),
            available ? T($"已用 {Math.Round(100 * (library + other))}%", 14, Ink, true) : Empty(),
            Btn("刷新占用", () => Act("refresh-volume"), quiet: true)), h: 32));
        if (available)
        {
            Control Legend(string key, string color) => Cells("8,*", 6, Dot(color, 8), T(v.S(key), 12, Dim, false, true));
            body.Children.Add(Meter(library, other, 8));
            body.Children.Add(Cells("*,*,*", 8, Legend("library-label", Gold), Legend("other-label", "#84add9"), Legend("free-label", "#546170")));
        }
        return body;
    }
    Control ToolPage()
    {
        int gap = Compact ? 12 : 16, size = Compact ? 32 : 44;
        var heading = Sized(Cells($"{size},Auto,*", 12, Mark(Tab, size), T(labels[Tab], Compact ? 20 : 28, Ink, true), Drag(Empty())), h: size);
        var top = Stack(gap, heading);
        if (Page == "settings") top.Children.Add(Sized(Search("settings-query", settingsQuery, "搜索 MOD、设置项或说明", s =>
        {
            settingsQuery = s; ResetScroll("tools"); Send("settings-filter", s);
        }), h: 35));
        var cards = Stack(gap);
        cards.Margin = new Thickness(0, 0, 8, 0);
        foreach (var card in Rows("tool-cards"))
        {
            string priority = card.S("priority-name"), arg = card.S("argument");
            var paragraphs = Stack(8, T(card.S("title") + (priority != "" ? " 与 " + priority : ""), Compact ? 16 : 18, Ink, true, true));
            paragraphs.VerticalAlignment = VerticalAlignment.Center;
            if (priority != "")
            {
                var text = T("", 13, Dim, false, true);
                text.Inlines.AddRange(new Inline[] {
                    new Run($"两边都修改了 {card.N("overlap-count")} 处资源。当前 "),
                    new Run(priority){Foreground=Paint(Gold),FontWeight=FontWeights.Bold},
                    new Run(" 的加载优先级较高，实际效果由游戏决定。") });
                paragraphs.Children.Add(text);
            }
            if (card.S("body") != "") paragraphs.Children.Add(T(card.S("body"), 13, Dim, false, true));
            Control row = paragraphs;
            if (card.S("label") != "")
            {
                int width = Compact ? 120 : 132;
                var action = Sized(Btn(card.S("label"), () => Act(card.S("command"), arg), cards.Children.Count == 0), width, 36);
                Control commands = action;
                if (card.S("secondary") != "")
                {
                    var secondary = Sized(Btn(card.S("secondary"), () => Act(card.S("secondary-command"),
                        card.S("secondary-argument") == "" ? arg : card.S("secondary-argument")), quiet: true), width, 36);
                    commands = W < 880 ? Stack(6, action, secondary) : Across(8, secondary, action);
                }
                commands.VerticalAlignment = VerticalAlignment.Center;
                row = Cells("*,Auto", Compact ? 12 : 24, paragraphs, commands);
            }
            var contents = Stack(16, row);
            if (card.B("show-volume")) contents.Children.Add(StorageMeter());
            cards.Children.Add(Box(contents, PanelBg, new Thickness(Compact ? 16 : 24)));
        }
        var page = Bands("Auto,*", gap, top, Scroll("tools", cards));
        page.Margin = new Thickness(Gutter, Compact ? 8 : 16, Gutter, Gutter);
        return page;
    }
}
