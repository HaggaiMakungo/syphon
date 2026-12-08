using Avalonia;
using Avalonia.Controls;
using Avalonia.Media;
using Avalonia.VisualTree;

namespace Syphon.App.Controls;

public static class RoundedClip
{
    public static readonly AttachedProperty<bool> EnabledProperty =
        AvaloniaProperty.RegisterAttached<Border, bool>("Enabled", typeof(RoundedClip));

    static RoundedClip()
    {
        EnabledProperty.Changed.AddClassHandler<Border>(OnEnabledChanged);
    }

    public static bool GetEnabled(Border border) => border.GetValue(EnabledProperty);

    public static void SetEnabled(Border border, bool value) => border.SetValue(EnabledProperty, value);

    private static void OnEnabledChanged(Border border, AvaloniaPropertyChangedEventArgs e)
    {
        if (e.NewValue is true)
        {
            border.PropertyChanged += OnBorderPropertyChanged;
            if (border.Child is { } child)
                child.PropertyChanged += OnChildPropertyChanged;
            UpdateClip(border);
        }
        else
        {
            border.PropertyChanged -= OnBorderPropertyChanged;
            if (border.Child is { } child)
            {
                child.PropertyChanged -= OnChildPropertyChanged;
                child.Clip = null;
            }
        }
    }

    private static void OnBorderPropertyChanged(object? sender, AvaloniaPropertyChangedEventArgs e)
    {
        if (sender is not Border border)
            return;

        if (e.Property == Decorator.ChildProperty)
        {
            if (e.OldValue is Control oldChild)
            {
                oldChild.PropertyChanged -= OnChildPropertyChanged;
                oldChild.Clip = null;
            }

            if (e.NewValue is Control newChild && GetEnabled(border))
                newChild.PropertyChanged += OnChildPropertyChanged;

            UpdateClip(border);
            return;
        }

        if (e.Property == Visual.BoundsProperty ||
            e.Property == Border.CornerRadiusProperty ||
            e.Property == Border.BorderThicknessProperty ||
            e.Property == Decorator.PaddingProperty)
        {
            UpdateClip(border);
        }
    }

    private static void OnChildPropertyChanged(object? sender, AvaloniaPropertyChangedEventArgs e)
    {
        if (e.Property != Visual.BoundsProperty || sender is not Control child)
            return;

        var border = child.GetVisualParent() as Border ?? child.Parent as Border;
        if (border is not null && GetEnabled(border))
            UpdateClip(border);
    }

    private static void UpdateClip(Border border)
    {
        if (border.Child is not { } child)
            return;

        var size = child.Bounds.Size;
        if (size.Width <= 0 || size.Height <= 0)
        {
            child.Clip = null;
            return;
        }

        var radiusX = Math.Max(0, border.CornerRadius.TopLeft - (border.BorderThickness.Left + border.Padding.Left));
        var radiusY = Math.Max(0, border.CornerRadius.TopLeft - (border.BorderThickness.Top + border.Padding.Top));

        if (radiusX <= 0 && radiusY <= 0)
        {
            child.Clip = null;
            return;
        }

        var rect = new Rect(0, 0, size.Width, size.Height);
        if (child.Clip is RectangleGeometry existing &&
            existing.Rect == rect &&
            Math.Abs(existing.RadiusX - radiusX) < 0.01 &&
            Math.Abs(existing.RadiusY - radiusY) < 0.01)
        {
            return;
        }

        child.Clip = new RectangleGeometry(rect, radiusX, radiusY);
    }
}
