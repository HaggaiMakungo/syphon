using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Documents;
using Avalonia.Media;

namespace Syphon.App.Floating;

/// <summary>Outline icon drawn on a 24-unit grid in the inherited text colour.</summary>
public sealed class LineIcon : Control
{
    public static readonly StyledProperty<Geometry?> DataProperty = AvaloniaProperty.Register<LineIcon, Geometry?>(nameof(Data));
    public static readonly StyledProperty<double> ThicknessProperty = AvaloniaProperty.Register<LineIcon, double>(nameof(Thickness), 1.8);
    public static readonly StyledProperty<IBrush?> ForegroundProperty = TextElement.ForegroundProperty.AddOwner<LineIcon>();

    static LineIcon() => AffectsRender<LineIcon>(DataProperty, ThicknessProperty, ForegroundProperty);

    public Geometry? Data { get => GetValue(DataProperty); set => SetValue(DataProperty, value); }
    public double Thickness { get => GetValue(ThicknessProperty); set => SetValue(ThicknessProperty, value); }
    public IBrush? Foreground { get => GetValue(ForegroundProperty); set => SetValue(ForegroundProperty, value); }

    public override void Render(DrawingContext context)
    {
        if (Data is null)
            return;
        var scale = Math.Min(Bounds.Width, Bounds.Height) / 24;
        using var _ = context.PushTransform(Matrix.CreateScale(scale, scale));
        context.DrawGeometry(null, new Pen(Foreground, Thickness, lineCap: PenLineCap.Round, lineJoin: PenLineJoin.Round), Data);
    }
}

/// <summary>Thin rounded progress track.</summary>
public sealed class Meter : Control
{
    public static readonly StyledProperty<double> FractionProperty = AvaloniaProperty.Register<Meter, double>(nameof(Fraction));
    public static readonly StyledProperty<IBrush?> FillProperty = AvaloniaProperty.Register<Meter, IBrush?>(nameof(Fill));

    private static readonly IBrush Track = new SolidColorBrush(Color.Parse("#0e0e10"));

    static Meter() => AffectsRender<Meter>(FractionProperty, FillProperty);

    public double Fraction { get => GetValue(FractionProperty); set => SetValue(FractionProperty, value); }
    public IBrush? Fill { get => GetValue(FillProperty); set => SetValue(FillProperty, value); }

    public override void Render(DrawingContext context)
    {
        var radius = Bounds.Height / 2;
        var whole = new Rect(Bounds.Size);
        context.DrawRectangle(Track, null, new RoundedRect(whole, radius));
        var width = Bounds.Width * Math.Clamp(Fraction, 0, 1);
        if (width > 0)
            context.DrawRectangle(Fill, null, new RoundedRect(whole.WithWidth(Math.Max(width, Bounds.Height)), radius));
    }
}

/// <summary>The Woven Tide speed graph: a hatched area under a soft lavender line.</summary>
public sealed class TideGraph : Control
{
    private static readonly IBrush Weave = Hatch("#1abcadff", "#6bbcadff");
    private static readonly IBrush DimWeave = Hatch("#0abbbbbb", "#26bbbbbb");
    private static readonly IPen Line = new Pen(new SolidColorBrush(Color.Parse("#cfc4ff")), 1.6, lineJoin: PenLineJoin.Round);
    private static readonly IPen DimLine = new Pen(new SolidColorBrush(Color.Parse("#66bbbbbb")), 1.6, lineJoin: PenLineJoin.Round);

    private IReadOnlyList<double> values = [];
    private double top = 0.1;
    private bool dimmed;

    public void Show(IReadOnlyList<double> samples, double headroom, bool dim)
    {
        values = samples;
        top = headroom;
        dimmed = dim;
        InvalidateVisual();
    }

    public override void Render(DrawingContext context)
    {
        var (width, height) = (Bounds.Width, Bounds.Height);
        if (width <= 1 || height <= 1)
            return;

        const int count = FloatingTransferList.HistoryLength;
        var peak = Math.Max(1024 * 1024, values.Count > 0 ? values.Max() * 1.15 : 0);
        var padding = count - values.Count;
        var points = new Point[count];
        for (var i = 0; i < count; i++)
        {
            var value = i < padding ? 0 : values[i - padding];
            points[i] = new Point(i * width / (count - 1), height - value / peak * height * (1 - top));
        }

        var area = new StreamGeometry();
        using (var path = area.Open())
        {
            path.BeginFigure(new Point(0, height), true);
            foreach (var point in points)
                path.LineTo(point);
            path.LineTo(new Point(width, height));
            path.EndFigure(true);
        }
        var line = new StreamGeometry();
        using (var path = line.Open())
        {
            path.BeginFigure(points[0], false);
            foreach (var point in points.Skip(1))
                path.LineTo(point);
            path.EndFigure(false);
        }

        using var clip = context.PushClip(new Rect(Bounds.Size));
        context.DrawGeometry(dimmed ? DimWeave : Weave, null, area);
        context.DrawGeometry(null, dimmed ? DimLine : Line, line);
    }

    private static IBrush Hatch(string wash, string stripe) => new DrawingBrush
    {
        TileMode = TileMode.Tile,
        SourceRect = new RelativeRect(0, 0, 6, 6, RelativeUnit.Absolute),
        DestinationRect = new RelativeRect(0, 0, 6, 6, RelativeUnit.Absolute),
        Transform = new RotateTransform(45),
        Drawing = new DrawingGroup
        {
            Children =
            {
                new GeometryDrawing { Brush = new SolidColorBrush(Color.Parse(wash)), Geometry = new RectangleGeometry(new Rect(0, 0, 6, 6)) },
                new GeometryDrawing { Brush = new SolidColorBrush(Color.Parse(stripe)), Geometry = new RectangleGeometry(new Rect(0, 0, 2, 6)) },
            }
        }
    };
}
