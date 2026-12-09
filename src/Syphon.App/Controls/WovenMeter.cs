using Avalonia;
using Avalonia.Controls;
using Avalonia.Media;

namespace Syphon.App.Controls;

/// <summary>
/// The woven progress bar: a dark track with a hatched fill. A playlist draws one segment per item.
/// </summary>
public sealed class WovenMeter : Control
{
    public static readonly StyledProperty<double> FractionProperty = AvaloniaProperty.Register<WovenMeter, double>(nameof(Fraction));
    public static readonly StyledProperty<string?> ToneProperty = AvaloniaProperty.Register<WovenMeter, string?>(nameof(Tone), "active");
    public static readonly StyledProperty<int> SegmentsProperty = AvaloniaProperty.Register<WovenMeter, int>(nameof(Segments));
    public static readonly StyledProperty<int> SegmentsDoneProperty = AvaloniaProperty.Register<WovenMeter, int>(nameof(SegmentsDone));

    private static readonly IBrush Track = new SolidColorBrush(Color.Parse("#0b0b0d"));
    private static readonly Dictionary<string, IBrush> Fills = new()
    {
        ["active"] = Hatch("#8f85f0", "#7a6fe0"),
        ["paused"] = Hatch("#6b6778", "#57536a"),
        ["failed"] = Hatch("#d9708b", "#7a3a4c"),
        ["done"] = Hatch("#6f67c8", "#5a53a8"),
        ["good"] = new SolidColorBrush(Color.Parse("#8fd9a8")),
        ["mid"] = new SolidColorBrush(Color.Parse("#f5c469")),
        ["bad"] = new SolidColorBrush(Color.Parse("#e0708d")),
    };

    static WovenMeter() => AffectsRender<WovenMeter>(FractionProperty, ToneProperty, SegmentsProperty, SegmentsDoneProperty);

    public double Fraction { get => GetValue(FractionProperty); set => SetValue(FractionProperty, value); }
    public string? Tone { get => GetValue(ToneProperty); set => SetValue(ToneProperty, value); }
    public int Segments { get => GetValue(SegmentsProperty); set => SetValue(SegmentsProperty, value); }
    public int SegmentsDone { get => GetValue(SegmentsDoneProperty); set => SetValue(SegmentsDoneProperty, value); }

    protected override Size MeasureOverride(Size availableSize) =>
        new(double.IsInfinity(availableSize.Width) ? 0 : availableSize.Width, double.IsNaN(Height) ? 8 : Height);

    public override void Render(DrawingContext context)
    {
        var fill = Fills.GetValueOrDefault(Tone ?? "active", Fills["active"]);
        var height = Bounds.Height;
        var radius = height / 2;
        if (Segments > 1)
        {
            const double gap = 3;
            var width = (Bounds.Width - gap * (Segments - 1)) / Segments;
            if (width <= 1)
                return;
            for (var i = 0; i < Segments; i++)
            {
                var rect = new Rect(i * (width + gap), 0, width, height);
                context.DrawRectangle(i < SegmentsDone ? fill : Track, null, new RoundedRect(rect, radius));
            }
            return;
        }

        var whole = new Rect(Bounds.Size);
        context.DrawRectangle(Track, null, new RoundedRect(whole, radius));
        var filled = Bounds.Width * Math.Clamp(Fraction, 0, 1);
        if (filled > 0)
            context.DrawRectangle(fill, null, new RoundedRect(whole.WithWidth(Math.Max(filled, height)), radius));
    }

    private static IBrush Hatch(string a, string b) => new DrawingBrush
    {
        TileMode = TileMode.Tile,
        SourceRect = new RelativeRect(0, 0, 8, 8, RelativeUnit.Absolute),
        DestinationRect = new RelativeRect(0, 0, 8, 8, RelativeUnit.Absolute),
        Transform = new RotateTransform(45),
        Drawing = new DrawingGroup
        {
            Children =
            {
                new GeometryDrawing { Brush = new SolidColorBrush(Color.Parse(a)), Geometry = new RectangleGeometry(new Rect(0, 0, 8, 8)) },
                new GeometryDrawing { Brush = new SolidColorBrush(Color.Parse(b)), Geometry = new RectangleGeometry(new Rect(0, 0, 4, 8)) },
            }
        }
    };
}
