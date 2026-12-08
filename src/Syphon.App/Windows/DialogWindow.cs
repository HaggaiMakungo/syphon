using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Media;

namespace Syphon.App.Windows;

public class DialogWindow : Window
{
    public static readonly StyledProperty<object?> BodyContentProperty =
        AvaloniaProperty.Register<DialogWindow, object?>(nameof(BodyContent));

    public static readonly StyledProperty<object?> FooterContentProperty =
        AvaloniaProperty.Register<DialogWindow, object?>(nameof(FooterContent));

    private Control? headerPart;
    private Button? closePart;

    public object? BodyContent
    {
        get => GetValue(BodyContentProperty);
        set => SetValue(BodyContentProperty, value);
    }

    public object? FooterContent
    {
        get => GetValue(FooterContentProperty);
        set => SetValue(FooterContentProperty, value);
    }

    protected override Type StyleKeyOverride => typeof(DialogWindow);

    public DialogWindow()
    {
        SystemDecorations = SystemDecorations.None;
        TransparencyLevelHint = [WindowTransparencyLevel.Transparent];
        TransparencyBackgroundFallback = Brushes.Transparent;
        Background = Brushes.Transparent;
        WindowStartupLocation = WindowStartupLocation.CenterOwner;
        CanResize = false;
        SizeToContent = SizeToContent.Height;
        MaxHeight = 640;
        ShowInTaskbar = false;
        KeyDown += OnWindowKeyDown;
    }

    protected override void OnApplyTemplate(TemplateAppliedEventArgs e)
    {
        base.OnApplyTemplate(e);

        if (headerPart is not null)
            headerPart.PointerPressed -= OnHeaderPointerPressed;
        if (closePart is not null)
            closePart.Click -= OnCloseClicked;

        headerPart = e.NameScope.Find<Control>("PART_Header");
        closePart = e.NameScope.Find<Button>("PART_CloseButton");

        if (headerPart is not null)
            headerPart.PointerPressed += OnHeaderPointerPressed;
        if (closePart is not null)
            closePart.Click += OnCloseClicked;
    }

    private void OnHeaderPointerPressed(object? sender, PointerPressedEventArgs e)
    {
        if (e.GetCurrentPoint(this).Properties.IsLeftButtonPressed)
            BeginMoveDrag(e);
    }

    private void OnCloseClicked(object? sender, RoutedEventArgs e) => Close();

    private void OnWindowKeyDown(object? sender, KeyEventArgs e)
    {
        if (e.Key == Key.Escape)
        {
            e.Handled = true;
            Close();
        }
    }
}
