using Avalonia;
using Avalonia.Controls.Primitives;

namespace Syphon.App.Controls;

/// <summary>Displays WorldForge-style dual-shadow stamped/engraved heading text.</summary>
public sealed class EngravedText : TemplatedControl
{
    public static readonly StyledProperty<string?> TextProperty =
        AvaloniaProperty.Register<EngravedText, string?>(nameof(Text));

    public string? Text
    {
        get => GetValue(TextProperty);
        set => SetValue(TextProperty, value);
    }
}
