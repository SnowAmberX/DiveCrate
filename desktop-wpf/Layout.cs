using System.Windows.Controls.Primitives;

namespace DiveCrate;

internal sealed class TrackGrid : System.Windows.Controls.Grid
{
    string? columns, rows;
    double columnSpacing, rowSpacing;

    public double ColumnSpacing { get => columnSpacing; init { columnSpacing = value; SetColumns(); } }
    public double RowSpacing { get => rowSpacing; init { rowSpacing = value; SetRows(); } }

    public string Columns
    {
        init { columns = value; SetColumns(); }
    }

    public string Rows
    {
        init { rows = value; SetRows(); }
    }

    void SetColumns()
    {
        if (columns == null) return;
        ColumnDefinitions.Clear();
        foreach (var length in Parse(columns)) AddColumn(length);
    }

    void SetRows()
    {
        if (rows == null) return;
        RowDefinitions.Clear();
        foreach (var length in Parse(rows)) AddRow(length);
    }

    static IEnumerable<GridLength> Parse(string specification)
    {
        var converter = new GridLengthConverter();
        return specification.Split(',').Select(value => (GridLength)converter.ConvertFromInvariantString(value)!);
    }

    public void AddColumn(GridLength width)
    {
        if (ColumnDefinitions.Count != 0 && ColumnSpacing > 0)
            ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(ColumnSpacing) });
        ColumnDefinitions.Add(new ColumnDefinition { Width = width });
    }

    public void AddRow(GridLength height)
    {
        if (RowDefinitions.Count != 0 && RowSpacing > 0)
            RowDefinitions.Add(new RowDefinition { Height = new GridLength(RowSpacing) });
        RowDefinitions.Add(new RowDefinition { Height = height });
    }

    public void PlaceColumn(UIElement child, int index)
    {
        SetColumn(child, ColumnSpacing > 0 ? index * 2 : index);
        Children.Add(child);
    }

    public void PlaceRow(UIElement child, int index)
    {
        SetRow(child, RowSpacing > 0 ? index * 2 : index);
        Children.Add(child);
    }
}

internal sealed class SpacedStack : System.Windows.Controls.StackPanel
{
    public double Spacing { get; init; }

    protected override Size MeasureOverride(Size availableSize)
    {
        if (Spacing == 0) return base.MeasureOverride(availableSize);
        bool horizontal = Orientation == Orientation.Horizontal;
        var limit = horizontal
            ? new Size(double.PositiveInfinity, availableSize.Height)
            : new Size(availableSize.Width, double.PositiveInfinity);
        double major = 0, minor = 0;
        int count = 0;
        foreach (UIElement child in InternalChildren)
        {
            child.Measure(limit);
            if (child.Visibility == Visibility.Collapsed) continue;
            var desired = child.DesiredSize;
            major += horizontal ? desired.Width : desired.Height;
            minor = Math.Max(minor, horizontal ? desired.Height : desired.Width);
            count++;
        }
        major += Math.Max(0, count - 1) * Spacing;
        return horizontal ? new Size(major, minor) : new Size(minor, major);
    }

    protected override Size ArrangeOverride(Size finalSize)
    {
        if (Spacing == 0) return base.ArrangeOverride(finalSize);
        bool horizontal = Orientation == Orientation.Horizontal;
        double offset = 0;
        foreach (UIElement child in InternalChildren)
        {
            var size = child.DesiredSize;
            child.Arrange(horizontal
                ? new Rect(offset, 0, size.Width, Math.Max(finalSize.Height, size.Height))
                : new Rect(0, offset, Math.Max(finalSize.Width, size.Width), size.Height));
            if (child.Visibility != Visibility.Collapsed)
                offset += (horizontal ? size.Width : size.Height) + Spacing;
        }
        return finalSize;
    }
}

public sealed class ViewButton : System.Windows.Controls.Button
{
    public static readonly DependencyProperty RadiusProperty = DependencyProperty.Register(
        nameof(Radius), typeof(CornerRadius), typeof(ViewButton), new PropertyMetadata(default(CornerRadius)));
    public static readonly DependencyProperty HoverBrushProperty = DependencyProperty.Register(
        nameof(HoverBrush), typeof(Brush), typeof(ViewButton), new PropertyMetadata(Brushes.Transparent));
    public static readonly DependencyProperty PressedBrushProperty = DependencyProperty.Register(
        nameof(PressedBrush), typeof(Brush), typeof(ViewButton), new PropertyMetadata(Brushes.Transparent));

    public static readonly DependencyProperty DimWhenDisabledProperty = DependencyProperty.Register(
        nameof(DimWhenDisabled), typeof(bool), typeof(ViewButton), new PropertyMetadata(true));

    public bool DimWhenDisabled { get => (bool)GetValue(DimWhenDisabledProperty); set => SetValue(DimWhenDisabledProperty, value); }
    public CornerRadius Radius { get => (CornerRadius)GetValue(RadiusProperty); set => SetValue(RadiusProperty, value); }
    public Brush HoverBrush { get => (Brush)GetValue(HoverBrushProperty); set => SetValue(HoverBrushProperty, value); }
    public Brush PressedBrush { get => (Brush)GetValue(PressedBrushProperty); set => SetValue(PressedBrushProperty, value); }
}

public sealed class ViewTextBox : TextBox
{
    public static readonly DependencyProperty HintProperty = DependencyProperty.Register(
        nameof(Hint), typeof(string), typeof(ViewTextBox), new PropertyMetadata(""));

    public string Hint { get => (string)GetValue(HintProperty); set => SetValue(HintProperty, value); }
}

internal static class ViewTree
{
    public static IEnumerable<DependencyObject> Descendants(DependencyObject parent)
    {
        for (int index = 0; index < VisualTreeHelper.GetChildrenCount(parent); index++)
        {
            var child = VisualTreeHelper.GetChild(parent, index);
            yield return child;
            foreach (var nested in Descendants(child)) yield return nested;
        }
    }
}
