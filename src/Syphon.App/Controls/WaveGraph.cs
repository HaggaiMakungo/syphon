using Avalonia;
using Avalonia.Controls;
using Avalonia.Media;

namespace Syphon.App.Controls;

/// <summary>The spotlight's speed history: a hatched area under a pale line, stretched across the card.</summary>
public sealed class WaveGraph : Control
{
    private static readonly IBrush Hatch = new DrawingBrush
    {
        TileMode = TileMode.Tile,
        SourceRect = new RelativeRect(0, 0, 6, 6, RelativeUnit.Absolute),
        DestinationRect = new RelativeRect(0, 0, 6, 6, RelativeUnit.Absolute),
        Transform = new RotateTransform(45),
        Drawing = new DrawingGroup
        {
            Children =
            {
                new GeometryDrawing { Brush = new SolidColorBrush(Color.Parse("#8f85f0"), 0.12), Geometry = new RectangleGeometry(new Rect(0, 0, 6, 6)) },
                new GeometryDrawing { Brush = new SolidColorBrush(Color.Parse("#bcadff"), 0.28), Geometry = new RectangleGeometry(new Rect(0, 0, 2, 6)) },
            }
        }
    };

    private static readonly Pen Line = new(new SolidColorBrush(Color.Parse("#cfc4ff"), 0.75), 1.4, lineJoin: PenLineJoin.Round);
    private IReadOnlyList<double> samples = [];
    private bool live;

    public void Show(IReadOnlyList<double> values, bool isLive)
    {
        samples = values.ToArray();
        live = isLive;
        InvalidateVisual();
    }

    public override void Render(DrawingContext context)
    {
        var w = Bounds.Width;
        var h = Bounds.Height;
        if (w <= 0 || h <= 0)
            return;

        var n = samples.Count;
        var peak = n > 0 ? Math.Max(samples.Max(), 1) : 1;
        double Height(int i) => live && n > 1 ? 3 + samples[i] / peak * (h * 0.52) : 3;

        var points = new List<Point>();
        if (n < 2)
        {
            points.Add(new Point(0, h - 3));
            points.Add(new Point(w, h - 3));
        }
        else
        {
            for (var i = 0; i < n; i++)
                points.Add(new Point(i * w / (n - 1), h - Height(i)));
        }

        var area = new StreamGeometry();
        using (var g = area.Open())
        {
            g.BeginFigure(new Point(0, h), true);
            foreach (var pt in points)
                g.LineTo(pt);
            g.LineTo(new Point(w, h));
            g.EndFigure(true);
        }
        context.DrawGeometry(Hatch, null, area);

        var stroke = new StreamGeometry();
        using (var g = stroke.Open())
        {
            g.BeginFigure(points[0], false);
            for (var i = 1; i < points.Count; i++)
                g.LineTo(points[i]);
            g.EndFigure(false);
        }
        context.DrawGeometry(null, Line, stroke);
    }
}
