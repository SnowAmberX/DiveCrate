using System.Windows.Media.Effects;
using System.Globalization;
using System.Text.Json;

using VectorPath = System.Windows.Shapes.Path;

namespace DiveCrate;

internal sealed partial class MainWindow : Window
{
    private const string DialogBg = "#1f252c";
    private const string DialogLayers = "M2 9 L14 3 L26 9 L14 15 Z M2 14 L14 20 L26 14 M2 19 L14 25 L26 19";
    private const string DialogClipboard = "M8 4 H5 Q3 4 3 6 V20 Q3 22 5 22 H19 Q21 22 21 20 V6 Q21 4 19 4 H16 M8 2 H16 V6 H8 Z M7 11 H17 M7 16 H14";
    private const string DialogWarning = "M10.3 4 Q12 1 13.7 4 L22 19 Q23 21 20 21 H4 Q1 21 2 19 Z M12 8 V14 M12 16 V18";
    private const string DialogAdjustments = "M2 7 H6 M10 7 H22 M2 17 H14 M18 17 H22 M6 4 H10 V10 H6 Z M14 14 H18 V20 H14 Z";
    private const string DialogInformation = "M12 2 A10 10 0 1 1 11.99 2 Z M12 10 V17 M12 6 V8";


    private Control DialogContent(string kind) => kind switch
    {
        "profiles" => DialogMenu(true),
        "import" => DialogMenu(false),
        "about" => DialogAbout(),
        "updates" => UpdatePanel(),
        "form" => DialogForm(),
        _ => new Border(),
    };

    private Control DialogMenu(bool profiles)
    {
        var width = Math.Min(Compact ? 448 : 486, W - 24);
        var menu = new StackPanel
        {
            Spacing = Short ? 4 : Compact ? 8 : 16,
            Margin = new Thickness(Short ? 8 : Compact ? 16 : 24),
        };
        var header = new Grid { Columns = "*,32", Height = 32 };
        var title = DialogLabel(profiles ? "管理预设" : "导入 MOD", Short ? 19 : 23, weight: 680);
        title.Margin = new Thickness(Short ? 10 : 12, 0, 0, 0);
        DialogPlace(header, title, 0);
        DialogPlace(header, DialogCloseButton(), 1);
        menu.Children.Add(header);

        if (profiles)
        {
            menu.Children.Add(DialogCurrentProfile());
            var commands = new StackPanel { Spacing = Short ? 0 : 2 };
            var mayDelete = Rows("presets").Skip(1).Any();
            var height = Short ? 48 : Compact ? 60 : 72;
            commands.Children.Add(DialogCommand(0, "新建预设", "从空白开始，自由选择要启用的 MOD", "new-profile", height));
            commands.Children.Add(DialogCommand(1, "复制当前预设", "沿用当前的 MOD 开关和加载顺序", "copy-profile", height));
            commands.Children.Add(DialogCommand(2, "重命名当前预设", "只修改名称，保留原有设置", "rename-profile", height));
            commands.Children.Add(DialogCommand(3, "删除其他预设",
                mayDelete ? "选择另一套预设，MOD 文件会保留" : "当前预设不能删除", "delete-profile", height, mayDelete));
            menu.Children.Add(commands);
        }
        else
        {
            var caption = DialogLabel("选择 MOD 来源，检查内容后再导入。", 14, "#c3cbd4");
            caption.Margin = new Thickness(12, 0, 0, 0);
            menu.Children.Add(caption);
            var commands = new StackPanel { Spacing = 4 };
            var height = Compact ? 60 : 74;
            commands.Children.Add(DialogCommand(4, "选择压缩包", "支持 ZIP、7Z 和 RAR，可多选", "packages", height));
            commands.Children.Add(DialogCommand(5, "选择文件夹", "从已解压的 MOD 目录导入", "package-folder", height));
            var hint = DialogLabel("也可以直接把文件拖到主窗口", 13, Dim);
            hint.Height = 32;
            hint.Margin = new Thickness(14, 0, 0, 0);
            commands.Children.Add(hint);
            menu.Children.Add(commands);
        }

        return DialogSurface(Scroll(profiles ? "profiles-menu" : "import-menu", menu), width, H - 20);
    }

    private Control DialogCurrentProfile()
    {
        var height = Short ? 32 : Compact ? 72 : 88;
        var markSize = Short ? 18 : Compact ? 36 : 42;
        var card = new Grid { Height = height, Background = Paint("#2a313a"), ClipToBounds = true };
        if (!Short)
        {
            var angle = DialogGlyph("M8 0 L88 90 H170 V0 Z", 170, height, 170, 90, fill: "#1bffd05b");
            angle.HorizontalAlignment = HorizontalAlignment.Right;
            card.Children.Add(angle);
        }

        var content = new Grid
        {
            Columns = Short ? "Auto,Auto,*,Auto" : "Auto,*,Auto",
            ColumnSpacing = Short ? 9 : 14,
            Margin = new Thickness(Short ? 12 : 18, 0, Short ? 12 : 22, 0),
        };
        var mark = new Border
        {
            Width = markSize,
            Height = markSize,
            VerticalAlignment = VerticalAlignment.Center,
            Background = Paint(Short ? "#00000000" : Gold),
            Child = DialogGlyph(DialogLayers, Short ? 18 : 23, Short ? 18 : 23, 28, 28,
                stroke: Short ? Gold : "#352c13", thickness: 1.8),
        };
        DialogPlace(content, mark, 0);
        var name = DialogLabel(S("active-name"), Short ? 14 : Compact ? 17 : 20, weight: 650, wrap: !Short);
        name.MaxHeight = Short ? 21 : Compact ? 43 : 52;
        name.ClipToBounds = true;
        if (Short)
        {
            name.TextTrimming = TextTrimming.CharacterEllipsis;
            DialogPlace(content, DialogLabel("当前预设", 13, Dim), 1);
            DialogPlace(content, name, 2);
            DialogPlace(content, DialogLabel($"已启用 {N("enabled-total")} 个 MOD", 13, Gold), 3);
        }
        else
        {
            var labels = new StackPanel { Spacing = 4, VerticalAlignment = VerticalAlignment.Center };
            labels.Children.Add(DialogLabel("当前预设", 13, Dim));
            labels.Children.Add(name);
            DialogPlace(content, labels, 1);

            var count = new StackPanel { Spacing = 1, VerticalAlignment = VerticalAlignment.Center };
            var number = DialogLabel(N("enabled-total").ToString(CultureInfo.InvariantCulture), Compact ? 24 : 30, Gold, 720);
            number.TextAlignment = TextAlignment.Right;
            var unit = DialogLabel("已启用 MOD", 12, "#e4d9bd");
            unit.TextAlignment = TextAlignment.Right;
            count.Children.Add(number);
            count.Children.Add(unit);
            DialogPlace(content, count, 2);
        }

        card.Children.Add(content);
        return card;
    }

    private Control DialogCommand(int symbol, string title, string description, string action, double height, bool enabled = true)
    {
        var path = symbol switch
        {
            0 => "M5 3 H13 L18.5 8.5 V20 Q18.5 21 17.5 21 H6 Q5 21 5 20 Z M13 3 V8.5 H18.5 M8.5 14 H15 M11.75 10.75 V17.25",
            1 => "M8 6 V4.5 Q8 3.5 9 3.5 H19 Q20 3.5 20 4.5 V15 Q20 16 19 16 H17.5 M4 8 H15 Q16 8 16 9 V20 Q16 21 15 21 H4 Q3 21 3 20 V9 Q3 8 4 8 Z",
            2 => "M3 20.5 H17.5 M5 15.5 L16.75 3.75 Q17.5 3 18.25 3.75 L20.25 5.75 Q21 6.5 20.25 7.25 L8.5 19 L4 20 Z M14.75 5.75 L18.25 9.25",
            3 => "M4 6 H20 M8.5 6 V4 Q8.5 3 9.5 3 H14.5 Q15.5 3 15.5 4 V6 M6 6 L7 20 Q7.1 21 8 21 H16 Q16.9 21 17 20 L18 6 M10 10 V17 M14 10 V17",
            4 => "M5 3 H14 L19 8 V20 Q19 21 18 21 H6 Q5 21 5 20 Z M14 3 V8 H19 M9.5 3.5 H12 M12 6 H14 M9.5 8.5 H12 M12 11 H14 M9.5 14 H13.5 V17 H9.5 Z",
            _ => "M3 7 Q3 6 4 6 H9 L11 8 H20 Q21 8 21 9 V18.5 Q21 19.5 20 19.5 H4 Q3 19.5 3 18.5 Z M3 11 H21",
        };
        var tone = !enabled ? "#828d98" : symbol switch
        {
            3 => "#f2a9a5",
            1 or 5 => "#a6c8fa",
            2 => "#92d6c4",
            _ => "#ffda82",
        };
        var badgeSize = Compact ? 34 : 40;
        var glyphSize = Compact ? 18 : 21;
        var body = new Grid
        {
            Columns = "Auto,*,Auto",
            ColumnSpacing = Compact ? 12 : 16,
            Margin = new Thickness(Compact ? 10 : 14, 0, Compact ? 11 : 14, 0),
        };
        var badge = new Border
        {
            Width = badgeSize,
            Height = badgeSize,
            VerticalAlignment = VerticalAlignment.Center,
            Background = Paint((enabled ? "#1f" : "#0f") + tone[1..]),
            Child = DialogGlyph(path, glyphSize, glyphSize, 24, 24, stroke: tone, thickness: 1.55),
        };
        var labels = new StackPanel { Spacing = 5, VerticalAlignment = VerticalAlignment.Center };
        var titleText = DialogLabel(title, Compact ? 15 : 16, !enabled ? "#8793a1" : symbol == 3 ? tone : Ink, 650);
        titleText.Height = Compact ? 20 : 21;
        var descriptionText = DialogLabel(description, 13, enabled ? Dim : "#788694");
        descriptionText.Height = Compact ? 16 : 17;
        labels.Children.Add(titleText);
        labels.Children.Add(descriptionText);
        DialogPlace(body, badge, 0);
        DialogPlace(body, labels, 1);
        if (enabled)
            DialogPlace(body, DialogGlyph("M2 1.5 L6 5.5 L2 9.5", 9, 11, 9, 11, stroke: "#8593a2", thickness: 1.2), 2);

        var button = DialogHit(body, title, () => Act(action), "#00000000", "#0dffffff");
        button.Height = height;
        button.IsEnabled = enabled;
        AutomationProperties.SetHelpText(button, description);
        return button;
    }

    private Control DialogAbout()
    {
        var padding = Compact ? 20 : 26;
        var logoSize = Compact ? 60 : 72;
        var header = new Grid { Height = Compact ? 96 : 116, Background = Paint(Shell) };
        var brand = new StackPanel
        {
            Orientation = Orientation.Horizontal,
            Spacing = 14,
            Margin = new Thickness(Compact ? 14 : 20, 0, 0, 0),
            VerticalAlignment = VerticalAlignment.Center,
        };
        brand.Children.Add(new Image { Source = Logo, Width = logoSize, Height = logoSize });
        var names = new StackPanel { Spacing = 3, VerticalAlignment = VerticalAlignment.Center };
        names.Children.Add(DialogLabel("DiveCrate", Compact ? 26 : 32, weight: 800));
        var version = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 12 };
        version.Children.Add(DialogLabel("潜兵整备箱", 14, Dim));
        version.Children.Add(DialogLabel("v" + S("app-version"), 13, Gold, 650));
        names.Children.Add(version);
        brand.Children.Add(names);
        header.Children.Add(brand);
        header.Children.Add(DialogStripes(5, 12, 8, 17, false, Gold));
        var close = DialogCloseButton();
        close.HorizontalAlignment = HorizontalAlignment.Right;
        close.VerticalAlignment = VerticalAlignment.Top;
        close.Margin = new Thickness(0, 8, 8, 0);
        header.Children.Add(close);

        var details = new StackPanel { Spacing = 8, Margin = new Thickness(padding) };
        details.Children.Add(DialogLabel("绝地潜兵 2 · 本地 MOD 管理器", 16, weight: 650));
        details.Children.Add(DialogLabel("按预设整理 MOD，检查资源重叠，部署到游戏或导出到本地。", 13, Dim, wrap: true));
        var update = Btn("检查更新", () =>
        {
            if (sample != null) Act("app-updates");
            else OpenUpdates();
        }, quiet: true);
        update.Width = 92;
        update.Height = 34;
        update.HorizontalAlignment = HorizontalAlignment.Right;
        update.IsEnabled = !B("loading");
        AutomationProperties.SetName(update, "检查 DiveCrate 更新");
        details.Children.Add(update);

        var content = new StackPanel();
        content.Children.Add(header);
        content.Children.Add(details);
        return DialogSurface(content, Math.Min(Compact ? 444 : 484, W - 24), H - 24);
    }

    private Control DialogForm()
    {
        var title = S("dialog-title");
        var fields = Rows("form-rows").ToArray();
        var shortcuts = Rows("form-shortcuts").Select(row => row.GetString() ?? "").ToArray();
        var searchable = B("form-searchable");
        var danger = S("dialog-accept") is "确认删除" or "删除" or "确认清除";
        var padding = Short ? 12 : Compact ? 16 : 24;
        var gap = Short ? 8 : Compact ? 12 : 16;
        var width = Math.Min(searchable || shortcuts.Length > 0 || fields.Length > 3 ? 676 : 492, W - 24);
        var heading = DialogLabel(title, Short ? 18 : 22, weight: 670, wrap: true);
        heading.MaxHeight = Short ? 48 : 80;
        heading.ClipToBounds = true;
        var glyph = danger ? DialogWarning : searchable ? DialogAdjustments
            : fields.Length == 1 && fields[0].S("kind") == "note" ? DialogInformation : DialogClipboard;
        var header = new Grid
        {
            Columns = shortcuts.Length == 1 ? "Auto,*,116" : "Auto,*",
            ColumnSpacing = 12,
            MinHeight = 32,
        };
        var iconCell = new Border
        {
            Width = Short ? 26 : 32,
            Child = DialogGlyph(glyph, Short ? 22 : 28, Short ? 22 : 28, 24, 24,
                stroke: danger ? "#ffafa5" : "#f3cd77", thickness: 1.7),
        };
        DialogPlace(header, iconCell, 0);
        DialogPlace(header, heading, 1);

        var content = new Grid
        {
            Margin = new Thickness(padding),
            RowSpacing = gap,
        };
        var rowIndex = 0;
        void AddRow(Control control, bool expand = false)
        {
            content.AddRow(expand ? new GridLength(1, GridUnitType.Star) : GridLength.Auto);
            content.PlaceRow(control, rowIndex++);
        }
        AddRow(header);

        if (shortcuts.Length == 1)
            DialogPlace(header, DialogShortcut(shortcuts[0], 0), 2);
        if (shortcuts.Length > 1)
        {
            var actions = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
            for (var i = 0; i < shortcuts.Length; i++)
            {
                var button = DialogShortcut(shortcuts[i], i);
                button.Width = 120;
                actions.Children.Add(button);
            }
            AddRow(actions);
        }
        if (searchable)
            AddRow(DialogInput("form-query", S("form-query"), "搜索设置项和说明", "搜索设置项和说明",
                value => Send("form-filter", value), 36, search: true));

        var fieldsContent = DialogFields(fields, width - 2 * padding - 6, searchable);
        fieldsContent.Margin = new Thickness(0, 0, 6, 0);
        var scroll = Scroll("form-body:" + title, fieldsContent);
        scroll.MinHeight = 40;
        AddRow(scroll, expand: true);

        var warning = S("dialog-warning");
        if (warning.Length > 0)
        {
            var text = DialogLabel(warning, 13, "#ffb4ab", wrap: true);
            text.Margin = new Thickness(0, 0, 6, 0);
            var warningScroll = Scroll("form-warning:" + title, text);
            warningScroll.MaxHeight = Short ? 36 : 68;
            AddRow(warningScroll);
        }

        var footer = new StackPanel
        {
            Orientation = Orientation.Horizontal,
            Spacing = 10,
            Height = Short ? 34 : 40,
            HorizontalAlignment = HorizontalAlignment.Right,
        };
        var cancel = S("dialog-cancel");
        if (cancel.Length > 0)
        {
            var button = DialogAction(cancel, () => Send("form-finish", false), "#00000000", "#12ffffff", 14);
            button.Width = 94;
            footer.Children.Add(button);
        }
        var accept = S("dialog-accept");
        if (accept.Length > 0)
        {
            var button = DialogAction(accept, () => Send("form-finish", true),
                danger ? "#f3a398" : Gold, danger ? "#ffb9ad" : "#ffde8c", 14, "#201a0f");
            button.Width = 126;
            footer.Children.Add(button);
        }
        AddRow(footer);

        var sheet = new Grid();
        sheet.Children.Add(content);
        if (searchable)
            sheet.Children.Add(DialogStripes(11, 9, 6, 0, true, "#80ffd05b", 94));
        return DialogSurface(sheet, width, H - 24);
    }

    private Button DialogShortcut(string title, int index)
    {
        var button = DialogAction(title, () => Send("form-shortcut", index), "#303944", "#434c58", 13);
        button.Height = 32;
        return button;
    }

    private StackPanel DialogFields(JsonElement[] fields, double width, bool searchable)
    {
        var content = new StackPanel();
        var columns = width >= 494 ? 3 : width >= 340 ? 2 : 1;
        for (var i = 0; i < fields.Length;)
        {
            var field = fields[i];
            var position = field.N("group-pos");
            var grouped = position > 0 && columns > 1;
            var paired = !grouped && width >= 490 && searchable && i + 1 < fields.Length
                && (i == 0 || fields[i - 1].S("kind") != "text")
                && field.S("kind") == "text" && fields[i + 1].S("kind") == "text"
                && field.B("steppable") != fields[i + 1].B("steppable");
            var slots = grouped ? columns : paired ? 2 : 1;
            var row = new Grid
            {
                ColumnSpacing = grouped ? 8 : 16,
                Margin = new Thickness(0, i == 0 ? 0 : position > 1 ? 8 : Compact ? 10 : 16, 0, 0),
            };
            var consumed = 0;
            for (var col = 0; col < slots; col++)
            {
                var valid = col == consumed && i + col < fields.Length && (col == 0 || paired
                    || grouped && fields[i + col].N("group-pos") == position + col);
                var ratio = paired && valid && !fields[i + col].B("steppable") ? 1.7 : 1;
                row.AddColumn(new GridLength(ratio, GridUnitType.Star));
                if (!valid)
                    continue;
                DialogPlace(row, DialogField(fields[i + col], grouped, i == 0), col);
                consumed++;
            }
            content.Children.Add(row);
            i += consumed;
        }
        if (fields.Length == 0 && searchable)
        {
            var empty = DialogLabel("没有匹配的设置", 13, Dim);
            empty.Height = 42;
            content.Children.Add(empty);
        }
        return content;
    }

    private Control DialogField(JsonElement field, bool tile, bool first)
    {
        var kind = field.S("kind");
        var key = field.S("key");
        var label = field.S("label");
        var note = field.S("note");
        var editable = field.B("editable");
        var height = Compact ? 36 : 42;
        void Change(string value) => Send("form-change", key, value);

        var body = new StackPanel { Spacing = Compact ? 5 : 8 };
        switch (kind)
        {
            case "heading":
                body.Margin = new Thickness(0, first ? 0 : 8, 0, 0);
                body.Children.Add(DialogLabel(label, 16, "#f7d586", 700, true));
                break;
            case "check":
                body.Children.Add(DialogCheck(field, tile, () => Change(field.B("checked") ? "0" : "1")));
                break;
            case "toggle":
                var known = field.N("index") is 0 or 1;
                var on = field.N("index") == 0;
                var toggleRow = new Grid
                {
                    Columns = "*,42,44",
                    ColumnSpacing = 12,
                    MinHeight = height,
                };
                var toggleLabels = new StackPanel { Spacing = 4, VerticalAlignment = VerticalAlignment.Center };
                toggleLabels.Children.Add(DialogLabel(label, 14, weight: 600, wrap: true));
                if (note.Length > 0)
                    toggleLabels.Children.Add(DialogLabel(note, 13, Dim, wrap: true));
                DialogPlace(toggleRow, toggleLabels, 0);
                if (!known)
                    DialogPlace(toggleRow, DialogLabel("未设置", 12, Dim), 1);
                var toggle = Switch(on, () => Change(on ? "1" : "0"), label);
                toggle.Width = 44;
                toggle.Height = height;
                toggle.IsEnabled = editable;
                toggle.Opacity = known ? 1 : 0.65;
                AutomationProperties.SetHelpText(toggle, known ? note : "未设置。启用后可以保存。");
                DialogPlace(toggleRow, toggle, 2);
                body.Children.Add(toggleRow);
                break;
            case "text":
                body.Children.Add(DialogLabel(label, 14, weight: 600, wrap: true));
                body.Children.Add(DialogInput("form:" + key, formEdits.GetValueOrDefault(key, field.S("text")), "", label, Change, height,
                    field: field));
                break;
            case "choice":
                body.Children.Add(DialogLabel(label, 14, weight: 600, wrap: true));
                var choice = Choice(field.Strings("choices"), formEdits.TryGetValue(key, out var saved) && int.TryParse(saved, out var choiceIndex) ? choiceIndex : field.N("index"),
                    index => Change(index.ToString(CultureInfo.InvariantCulture)));
                choice.Height = height;
                choice.HorizontalAlignment = HorizontalAlignment.Stretch;
                choice.IsEnabled = editable;
                AutomationProperties.SetName(choice, label);
                body.Children.Add(choice);
                break;
            case "folder":
                body.Children.Add(DialogLabel(label, 14, weight: 600, wrap: true));
                var folderRow = new Grid
                {
                    Columns = "*,106",
                    ColumnSpacing = 12,
                    Margin = new Thickness(14, 8, 8, 8),
                };
                var path = field.S("text");
                var folderPath = DialogLabel(path.Length == 0 ? "尚未选择" : path, 13, Dim, wrap: true);
                folderPath.TextWrapping = TextWrapping.Wrap;
                DialogPlace(folderRow, folderPath, 0);
                var choose = DialogAction("选择文件夹", () => Send("form-folder", key), "#00000000", "#12ffffff", 14);
                choose.Height = 36;
                choose.IsEnabled = editable;
                DialogPlace(folderRow, choose, 1);
                body.Children.Add(new Border { Background = Paint("#151b21"), Child = folderRow });
                break;
        }
        if (kind != "toggle" && note.Length > 0)
            body.Children.Add(DialogLabel(note, kind == "note" && !Compact ? 14 : 13,
                kind == "note" ? "#c4cbd3" : Dim, wrap: true));
        return body;
    }

    private Control DialogInput(string tag, string value, string placeholder, string label,
        Action<string> edited, double height, bool search = false, JsonElement? field = null)
    {
        var editable = field?.B("editable") ?? true;
        var steppable = field?.B("steppable") ?? false;
        var box = new Grid
        {
            Height = height,
            Columns = steppable ? "40,*,40" : "30,*",
            Background = Paint("#12181e"),
        };
        var input = Entry(tag, value, placeholder, edited);
        input.Height = height;
        input.MinHeight = 0;
        input.MinWidth = 0;
        input.IsEnabled = editable;
        input.TextAlignment = steppable ? TextAlignment.Center : TextAlignment.Left;
        AutomationProperties.SetName(input, label);
        DialogPlace(box, input, 1);

        if (steppable && field is { } model)
        {
            var key = model.S("key");
            var minus = DialogAction("−", () => Send("form-step", key, -1), "#2d3743", "#455261", 19);
            var plus = DialogAction("+", () => Send("form-step", key, 1), "#2d3743", "#455261", 19);
            minus.Margin = plus.Margin = new Thickness(5);
            minus.IsEnabled = editable && model.B("can-decrease");
            plus.IsEnabled = editable && model.B("can-increase");
            AutomationProperties.SetName(minus, "减小" + label);
            AutomationProperties.SetName(plus, "增大" + label);
            DialogPlace(box, minus, 0);
            DialogPlace(box, plus, 2);
        }
        else
        {
            var icon = search ? "M17 10 A7 7 0 1 0 3 10 A7 7 0 1 0 17 10 M15 15 L21 21"
                : label == "队伍标签" ? "M13 8 A4 4 0 1 0 5 8 A4 4 0 1 0 13 8 M2 20 V19 Q2 15 9 15 Q16 15 16 19 V20 M17 5 Q22 8 17 11 M19 15 Q22 16 22 20"
                : "M4 5 H20 M12 5 V19 M8 19 H16";
            var mark = DialogGlyph(icon, 17, 17, 24, 24, stroke: Dim, thickness: 1.8);
            mark.Margin = new Thickness(7, 0, 0, 0);
            var inset = new Border { Background = Paint("#00000000"), Child = mark };
            inset.MouseLeftButtonDown += (_, _) => input.Focus();
            DialogPlace(box, inset, 0);
        }

        var baseline = new Border
        {
            Height = 1,
            Background = Paint("#51606c"),
            VerticalAlignment = VerticalAlignment.Bottom,
            IsHitTestVisible = false,
        };
        Grid.SetColumnSpan(baseline, steppable ? 3 : 2);
        box.Children.Add(baseline);
        var accent = new Border
        {
            Width = 3,
            Background = Paint(Gold),
            HorizontalAlignment = HorizontalAlignment.Left,
            IsHitTestVisible = false,
            Visibility = Visibility.Hidden,
        };
        box.Children.Add(accent);
        input.GotFocus += (_, _) =>
        {
            box.Background = Paint("#171e25");
            baseline.Visibility = Visibility.Hidden;
            accent.Visibility = Visibility.Visible;
        };
        input.LostFocus += (_, _) =>
        {
            box.Background = Paint("#12181e");
            baseline.Visibility = Visibility.Visible;
            accent.Visibility = Visibility.Hidden;
        };
        box.Opacity = editable ? 1 : 0.55;
        return box;
    }

    static string OptionSymbol(string label) => label switch
    {
        "任务目标" or "任务标记" or "Objectives" => "M20 12 A8 8 0 1 0 4 12 A8 8 0 1 0 20 12 M12 1 V7 M12 17 V23 M1 12 H7 M17 12 H23 M11 12 H13",
        "补给箱" or "补给箱发光" or "Supplies" => "M3 7 L12 2 L21 7 V17 L12 22 L3 17 Z M3 7 L12 12 L21 7 M12 12 V22 M7.5 4.5 L16.5 9.5",
        "特殊警报" or "Special alerts" => "M12 3 L22 20 H2 Z M12 9 V13 M12 16 V17",
        _ => "M2 7 L12 2 L22 7 L12 12 Z M2 12 L12 17 L22 12 M2 17 L12 22 L22 17",
    };

    private Control DialogCheck(JsonElement field, bool tile, Action click)
    {
        var label = field.S("label");
        var on = field.B("checked");
        var editable = field.B("editable");
        var icon = OptionSymbol(label);
        var body = new Grid { MinHeight = tile ? 74 : 40 };
        var glyph = DialogGlyph(icon, tile ? 20 : 18, tile ? 20 : 18, 24, 24, stroke: on ? Gold : Dim, thickness: 1.8);
        glyph.HorizontalAlignment = HorizontalAlignment.Left;
        glyph.VerticalAlignment = tile ? VerticalAlignment.Top : VerticalAlignment.Center;
        glyph.Margin = new Thickness(12, tile ? 12 : 0, 0, 0);
        body.Children.Add(glyph);
        var indicator = new Border
        {
            Width = 17,
            Height = 17,
            HorizontalAlignment = HorizontalAlignment.Right,
            VerticalAlignment = tile ? VerticalAlignment.Top : VerticalAlignment.Center,
            Margin = new Thickness(0, tile ? 12 : 0, 12, 0),
            Background = Paint(on ? Gold : "#171d24"),
            BorderBrush = Paint(on ? Gold : "#8796a7"),
            BorderThickness = new Thickness(1),
        };
        if (on)
            indicator.Child = DialogGlyph("M1.5 5.7 L4.2 8.3 L9.5 2.5", 13, 13, 11, 11, stroke: "#161812", thickness: 2);
        body.Children.Add(indicator);
        var name = DialogLabel(label, 14, on ? Ink : "#c1ccd6", 500, true);
        name.Margin = tile ? new Thickness(12, 38, 12, 12) : new Thickness(40, 8, 40, 8);
        body.Children.Add(name);
        if (on)
        {
            body.Children.Add(new Border
            {
                Width = 3,
                HorizontalAlignment = HorizontalAlignment.Left,
                Background = Paint(Gold),
                IsHitTestVisible = false,
            });
        }
        var button = DialogHit(body, label, click, on ? "#39352a" : "#28313b", on ? "#49412d" : "#34404d");
        button.Margin = new Thickness(1);
        button.IsEnabled = editable;
        button.Opacity = editable ? 1 : 0.55;
        button.SizeChanged += (_, _) =>
        {
            var w = button.ActualWidth;
            var h = button.ActualHeight;
            if (w > 8 && h > 8)
                button.Clip = Geometry.Parse(FormattableString.Invariant($"M0 0 H{w} V{h - 8} L{w - 8} {h} H0 Z"));
        };
        return button;
    }

    private static Border DialogSurface(Control content, double width, double maxHeight) => new()
    {
        Child = content,
        Width = Math.Max(0, width),
        MaxHeight = Math.Max(0, maxHeight),
        Background = Paint(DialogBg),
        Effect = new DropShadowEffect { Color = Colors.Black, Opacity = 0.38, ShadowDepth = 9, Direction = 270, BlurRadius = 26 },
    };

    private Button DialogCloseButton()
    {
        var icon = DialogGlyph("M3 3 L11 11 M11 3 L3 11", 14, 14, 14, 14, stroke: Dim, thickness: 1.4);
        var button = DialogHit(icon, "返回", CloseDialog, "#00000000", Surface);
        button.Width = button.Height = 32;
        return button;
    }

    private static Button DialogAction(string label, Action click, string normal, string hover,
        double size, string text = Ink) =>
        DialogHit(DialogLabel(label, size, text, normal == Gold ? 650 : 400), label, click, normal, hover, center: true, radius: 2);

    private static Button DialogHit(Control body, string label, Action click, string normal, string hover,
        bool center = false, double radius = 0)
    {
        var button = Hit(body, label, click, normal, hover);
        button.Radius = new CornerRadius(radius);
        button.VerticalContentAlignment = VerticalAlignment.Stretch;
        if (!center) FillButton(button);
        return button;
    }

    private static TextBlock DialogLabel(string text, double size, string color = Ink, int weight = 400, bool wrap = false)
    {
        var label = T(text, size, color, wrap: wrap);
        label.FontWeight = FontWeight.FromOpenTypeWeight(weight);
        label.VerticalAlignment = VerticalAlignment.Center;
        return label;
    }

    private static void DialogPlace(Grid grid, Control control, int column)
    {
        grid.PlaceColumn(control, column);
    }

    private static Viewbox DialogGlyph(string data, double width, double height, double viewWidth, double viewHeight,
        string? stroke = null, string? fill = null, double thickness = 1)
    {
        var canvas = new Canvas { Width = viewWidth, Height = viewHeight };
        canvas.Children.Add(new VectorPath
        {
            Data = Geometry.Parse(data),
            Fill = fill is null ? null : Paint(fill),
            Stroke = stroke is null ? null : Paint(stroke),
            StrokeThickness = thickness,
            Stretch = Stretch.None,
        });
        return new Viewbox
        {
            Child = canvas,
            Width = width,
            Height = height,
            Stretch = Stretch.Fill,
            HorizontalAlignment = HorizontalAlignment.Center,
            VerticalAlignment = VerticalAlignment.Center,
            IsHitTestVisible = false,
        };
    }

    private static Control DialogStripes(int count, double width, double height, double right, bool top, string color,
        double? clipWidth = null)
    {
        var stripes = new Canvas
        {
            Width = clipWidth ?? count * width,
            Height = height,
            HorizontalAlignment = HorizontalAlignment.Right,
            VerticalAlignment = top ? VerticalAlignment.Top : VerticalAlignment.Bottom,
            Margin = new Thickness(0, 0, right, 0),
            ClipToBounds = true,
            IsHitTestVisible = false,
        };
        var path = top ? "M0 6 L4 0 H9 L5 6 Z" : "M0 8 L5 0 H12 L7 8 Z";
        for (var i = 0; i < count; i++)
        {
            var stripe = DialogGlyph(path, width, height, width, height, fill: color);
            Canvas.SetLeft(stripe, i * width);
            stripes.Children.Add(stripe);
        }
        return stripes;
    }
}
