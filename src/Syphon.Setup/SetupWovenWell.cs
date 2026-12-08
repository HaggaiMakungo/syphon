using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;

namespace Syphon.Setup;

public sealed class SetupWovenWell : Border
{
    private static readonly LinearGradientBrush Stripes = CreateStripes();
    private static readonly Pen[] Depth = [Edge(0x65), Edge(0x49), Edge(0x2B), Edge(0x0A)];

    protected override void OnRender(DrawingContext context)
    {
        var size = RenderSize;
        if (size.Width <= 0 || size.Height <= 0) return;
        double radius = Math.Min(CornerRadius.TopLeft, Math.Min(size.Width, size.Height) / 2);
        context.DrawRoundedRectangle(Stripes, null, new Rect(size), radius, radius);
        for (int i = 0; i < Depth.Length && i * 2 + 1 < Math.Min(size.Width, size.Height); i++)
        {
            double inset = i + 0.5;
            double edgeRadius = Math.Max(0, radius - inset);
            context.DrawRoundedRectangle(null, Depth[i],
                new Rect(inset, inset, size.Width - 2 * inset, size.Height - 2 * inset), edgeRadius, edgeRadius);
        }
        base.OnRender(context);
    }

    private static Pen Edge(byte opacity)
    {
        var pen = new Pen(new SolidColorBrush(Color.FromArgb(opacity, 0, 0, 0)), 1);
        pen.Freeze();
        return pen;
    }

    private static LinearGradientBrush CreateStripes()
    {
        var baseColor = Color.FromRgb(23, 23, 25);
        var stripe = Color.FromRgb(30, 30, 32);
        var brush = new LinearGradientBrush
        {
            MappingMode = BrushMappingMode.Absolute,
            SpreadMethod = GradientSpreadMethod.Repeat,
            StartPoint = new Point(1.4, 0),
            EndPoint = new Point(4.228427, 2.828427),
            GradientStops = [new(baseColor, 0), new(baseColor, 0.76), new(stripe, 0.76), new(stripe, 1)]
        };
        brush.Freeze();
        return brush;
    }
}
