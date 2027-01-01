using Shape = System.Windows.Shapes.Path;

namespace DiveCrate;

internal sealed partial class MainWindow
{
    const string Shell = "#101419", ContentBg = "#151a20", PanelBg = "#1b2129", Surface = "#252e39",
        Line = "#303944", Dim = "#a2afbe", Ink = "#f1f4f7", Gold = "#ffd05b", Mint = "#78dcc1",
        Clear = "#00000000", Tint = "#353023", DarkInk = "#19170f";
    static readonly Dictionary<string, Brush> brushes = [];
    static Brush Paint(string hex) => brushes.TryGetValue(hex, out var b) ? b : brushes[hex] = (Brush)new BrushConverter().ConvertFromInvariantString(hex)!;
    static TextBlock T(string text, double size = 13, string color = Ink, bool bold = false, bool wrap = false)
    {
        var label = new TextBlock
        {
            Text = text,
            FontSize = size,
            Foreground = Paint(color),
            FontWeight = bold ? FontWeights.Bold : FontWeights.Normal,
            LineHeight = Math.Ceiling(size * 1.18),
            TextWrapping = wrap ? TextWrapping.Wrap : TextWrapping.NoWrap,
            TextTrimming = wrap ? TextTrimming.None : TextTrimming.CharacterEllipsis,
            VerticalAlignment = VerticalAlignment.Center
        };
        TextOptions.SetTextRenderingMode(label, TextRenderingMode.Grayscale);
        if (bold && size >= 20 && text.All(char.IsAsciiDigit)) label.FontWeight = FontWeights.Black;
        return label;
    }
    static Border Box(Control child, string color, Thickness padding = default) =>
        new() { Background = Paint(color), Child = child, Padding = padding };
    static TControl Sized<TControl>(TControl c, double w = double.NaN, double h = double.NaN) where TControl : Control
    { c.Width = w; c.Height = h; return c; }
    static TControl Centered<TControl>(TControl c) where TControl : Control
    { c.HorizontalAlignment = HorizontalAlignment.Center; c.VerticalAlignment = VerticalAlignment.Center; return c; }
    static StackPanel Stack(double gap, params Control[] controls)
    {
        var body = new StackPanel { Spacing = gap };
        foreach (var item in controls) body.Children.Add(item);
        return body;
    }
    static StackPanel Across(double gap, params Control[] controls)
    {
        var row = Stack(gap, controls);
        row.Orientation = Orientation.Horizontal;
        return row;
    }
    static Grid Cells(string widths, double gap, params Control[] controls)
    {
        var grid = new Grid { Columns = widths, ColumnSpacing = gap };
        for (var i = 0; i < controls.Length; i++) grid.PlaceColumn(controls[i], i);
        return grid;
    }
    static Grid Bands(string heights, double gap, params Control[] controls)
    {
        var grid = new Grid { Rows = heights, RowSpacing = gap };
        for (var i = 0; i < controls.Length; i++) grid.PlaceRow(controls[i], i);
        return grid;
    }
    static Control Empty() => new Border();
    static Button Btn(string label, Action click, bool primary = false, bool quiet = false, double size = 13)
    {
        var text = T(label, size, primary ? DarkInk : Ink, primary);
        var button = Hit(text, label, click, primary ? Gold : quiet ? Clear : "#222a34",
            primary ? "#ffdf89" : Surface);
        button.Padding = new Thickness(10, 0, 10, 0);
        return button;
    }
    static Button Hit(Control content, string name, Action click, string background = Clear, string hover = Surface)
    {
        var button = new Button
        {
            Content = content,
            Background = Paint(background),
            HoverBrush = Paint(hover),
            PressedBrush = Paint(background == Gold ? "#e9b546" : "#38414b"),
            Foreground = Paint(Ink),
            Padding = new Thickness(0),
            BorderThickness = new Thickness(0),
            Radius = new CornerRadius(2),
            HorizontalContentAlignment = HorizontalAlignment.Center,
            VerticalContentAlignment = VerticalAlignment.Center,
            MinHeight = 0,
            MinWidth = 0,
            ClipToBounds = true,
            Cursor = Cursors.Hand
        };
        AutomationProperties.SetName(button, name);
        button.Click += (_, _) => click();
        return button;
    }
    static Button FillButton(Button b) { b.HorizontalContentAlignment = HorizontalAlignment.Stretch; return b; }

    static Control Glyph(string path, string color, double size = 16, double thickness = 1.7)
    {
        var canvas = new Canvas
        {
            Width = 20,
            Height = 20,
            Children ={new Shape {
            Data=Geometry.Parse(path), Stroke=Paint(color), StrokeThickness=thickness }}
        };
        return Centered(new Viewbox { Width = size, Height = size, Child = canvas });
    }
    static readonly string[] symbols = [
        "M2 3 H8 V9 H2 Z M12 3 H18 V9 H12 Z M2 13 H8 V18 H2 Z M12 13 H18 V18 H12 Z",
        "M10 1.5 L17 4 V9 Q17 15 10 18.5 Q3 15 3 9 V4 Z M6.5 9.5 L9 12 L13.5 7.5",
        "M2 6 H5 M9 6 H18 M2 14 H11 M15 14 H18 M5 4 H9 V8 H5 Z M11 12 H15 V16 H11 Z",
        "M2 6 H17 M13 2 L17 6 L13 10 M18 14 H3 M7 10 L3 14 L7 18",
        "M2 4 H8 L10 6 H18 V16 H2 Z M2 9 H18",
        "M10 2.5 L18 6.8 L10 11.2 L2 6.8 Z M2 10.5 L10 14.8 L18 10.5 M2 14.2 L10 18.5 L18 14.2"
    ];
    const string Cube = "M10 1.5 L18 6 V14 L10 18.5 L2 14 V6 Z M2 6 L10 10.5 L18 6 M10 10.5 V18.5";
    static Control Mark(int index, int size)
    {
        var color = index switch { 0 => Gold, 1 => "#92d6c4", 2 or 4 => "#a6c8fa", 3 => "#cab6f3", _ => "#ffda82" };
        string path = index switch { 0 => Cube, 4 => "M2 12 L4.5 5 H15.5 L18 12 V16 H2 Z M2 12 H18 M5 14.5 H7 M13.5 14.5 H14.5", _ => symbols[index] };
        return Sized(Box(Glyph(path, color, size * .55, 1.6), "#1f" + color[1..]), size, size);
    }
    static Control Dot(string color, int size = 6) => Centered(new Border
    {
        Width = size,
        Height = size,
        Background = Paint(color),
        CornerRadius = new CornerRadius(size)
    });

    TextBox Entry(string key, string value, string placeholder, Action<string> edited)
    {
        var input = new ViewTextBox
        {
            Tag = key,
            Text = value,
            Hint = placeholder,
            FontSize = 13,
            MinWidth = 0,
            MinHeight = 0,
            VerticalContentAlignment = VerticalAlignment.Center,
            Padding = new Thickness(10, 0, 10, 0),
            Background = Paint("#12181e"),
            Foreground = Paint(Ink),
            BorderBrush = Paint("#51606c"),
            BorderThickness = new Thickness(0, 0, 0, 1)
        };
        entries[key] = input;
        AutomationProperties.SetName(input, placeholder.Length == 0 ? key : placeholder);
        input.TextChanged += (_, _) => { if (input.IsLoaded) edited(input.Text); };
        return input;
    }
    Control Search(string key, string value, string hint, Action<string> edited)
    {
        var input = Entry(key, value, hint, edited);
        input.Padding = new Thickness(38, 0, 6, 0);
        var icon = Glyph("M15 15 L19 19 M8.5 2 A6.5 6.5 0 1 1 8.49 2", Dim, 14, 2.3);
        icon.HorizontalAlignment = HorizontalAlignment.Left;
        icon.Margin = new Thickness(13, 0, 0, 0);
        icon.IsHitTestVisible = false;
        return new Grid { Children = { input, icon } };
    }
    static ComboBox Choice(string[] items, int index, Action<int> choose)
    {
        var combo = new ComboBox
        {
            ItemsSource = items,
            SelectedIndex = index,
            Height = 34,
            MinWidth = 0,
            FontSize = 12,
            Background = Paint("#292e36"),
            BorderBrush = Paint("#252932"),
            HorizontalAlignment = HorizontalAlignment.Stretch
        };
        combo.SelectionChanged += (_, _) => { if (combo.IsLoaded && combo.SelectedIndex >= 0) choose(combo.SelectedIndex); };
        return combo;
    }
    ScrollViewer Scroll(string id, Control content)
    {
        var view = new ScrollViewer
        {
            Content = content,
            HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled,
            VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
            CanContentScroll = false,
            Style = (Style)FindResource("ViewScroll")
        };
        scrolls.Add((id, view));
        if (offsets.TryGetValue(id, out var offset))
            view.Loaded += (_, _) =>
            {
                view.ScrollToHorizontalOffset(offset.X);
                view.ScrollToVerticalOffset(offset.Y);
            };
        return view;
    }
    static Button Switch(bool on, Action click, string name)
    {
        var thumb = new Border
        {
            Width = 15,
            Height = 15,
            HorizontalAlignment = on ? HorizontalAlignment.Right : HorizontalAlignment.Left,
            CornerRadius = new CornerRadius(2),
            Background = Paint(on ? "#282414" : "#d1d7dc")
        };
        var track = new Border
        {
            Width = 32,
            Height = 19,
            Padding = new Thickness(2),
            CornerRadius = new CornerRadius(3),
            Background = Paint(on ? Gold : "#35414e"),
            Child = thumb
        };
        return Hit(track, name, click, Clear, Clear);
    }
    static Button Option(string name, bool on, Action click, bool required = false, bool overlap = false)
    {
        var color = on ? Gold : Dim;
        var icon = DialogGlyph(OptionSymbol(name), 18, 18, 24, 24, stroke: color, thickness: 1.8);
        var check = new Border
        {
            Width = 17,
            Height = 17,
            Background = Paint(on ? Gold : ContentBg),
            BorderThickness = new Thickness(1),
            BorderBrush = Paint(on ? Gold : "#8a99ab"),
            Child = on ? Glyph(required ? "M5 9 H15 V17 H5 Z M7 9 V5 A3 3 0 1 1 13 5 V9" : "M4 10 L8 14 L16 5", DarkInk, 14, 2.6) : null
        };
        var label = Cells("20,*,6,17", 8, icon, T(name, 13, on ? Ink : "#bec8d4", false, true),
            overlap ? Dot(color, 5) : Empty(), check);
        var body = new Border
        {
            Child = label,
            BorderThickness = new Thickness(3, 0, 0, 0),
            BorderBrush = Paint(on ? Gold : Clear),
            Padding = new Thickness(8, 8, 11, 8),
            MinHeight = 38
        };
        var option = FillButton(Hit(body, name, click, on ? "#39352a" : "#28303a", on ? "#494233" : "#333e4b"));
        option.IsEnabled = !required;
        option.DimWhenDisabled = !required;
        option.Margin = new Thickness(1);
        AutomationProperties.SetName(option, (required ? "主用时必需 " : on ? "停用可选内容 " : "启用可选内容 ") + name + (overlap ? "，涉及重叠" : ""));
        option.SizeChanged += (_, e) =>
        {
            var w = e.NewSize.Width; var h = e.NewSize.Height;
            double cut = Math.Min(8, Math.Min(w, h));
            option.Clip = Geometry.Parse(FormattableString.Invariant($"M0 0 H{w} V{h - cut} L{w - cut} {h} H0 Z"));
        };
        return option;
    }
}
