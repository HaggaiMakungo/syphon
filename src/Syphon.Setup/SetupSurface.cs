using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Imaging;

namespace Syphon.Setup;

public sealed class SetupHalfRadius : System.Windows.Data.IValueConverter
{
    public object Convert(object value, Type targetType, object parameter, System.Globalization.CultureInfo culture) => new CornerRadius(value is double height ? height / 2 : 0);
    public object ConvertBack(object value, Type targetType, object parameter, System.Globalization.CultureInfo culture) => throw new NotSupportedException();
}

public sealed class SetupSurface : Border
{
    private static readonly ImageBrush Grain = CreateGrain();

    protected override void OnRender(DrawingContext drawingContext)
    {
        base.OnRender(drawingContext);
        if (RenderSize.Width <= 0 || RenderSize.Height <= 0)
            return;

        var radius = CornerRadius.TopLeft;
        drawingContext.DrawRoundedRectangle(Grain, null, new Rect(RenderSize), radius, radius);
    }

    private static ImageBrush CreateGrain()
    {
        var image = new BitmapImage(new Uri("pack://application:,,,/Syphon.Setup;component/Brand/browser-setup-grain.png"));
        var brush = new ImageBrush(image)
        {
            Opacity = 0.07,
            TileMode = TileMode.Tile,
            ViewportUnits = BrushMappingMode.Absolute,
            Viewport = new Rect(0, 0, image.PixelWidth, image.PixelHeight)
        };
        brush.Freeze();
        return brush;
    }
}
