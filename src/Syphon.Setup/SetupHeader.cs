using System.Reflection;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Markup;
using System.Windows.Media.Imaging;

namespace Syphon.Setup;

/// <summary>Crown header bar: logo, title, version and the close button. Dragging it moves the window.</summary>
public sealed class SetupHeader : Grid
{
    public Button CloseButton { get; }
    internal static string PackageVersion => (Assembly.GetEntryAssembly()?.GetCustomAttribute<AssemblyInformationalVersionAttribute>()?.InformationalVersion ?? "Beta").Split('+')[0];
    private readonly TextBlock titleText;
    public string Title { get => titleText.Text; set => titleText.Text = value; }

    public SetupHeader()
    {
        Height = 36;
        Margin = new Thickness(0, 0, 0, 6);
        Background = Brushes.Transparent;
        var left = new StackPanel { Orientation = Orientation.Horizontal, Margin = new Thickness(8, 0, 0, 0), VerticalAlignment = VerticalAlignment.Center };
        left.Children.Add(CreateLogo());
        left.Children.Add(titleText = new TextBlock { Text = "Syphon Setup", FontSize = 12.5, FontWeight = FontWeights.Bold, Margin = new Thickness(9, 0, 0, 0), VerticalAlignment = VerticalAlignment.Center, Foreground = new SolidColorBrush(Color.FromRgb(238, 234, 242)) });
        Children.Add(left);
        var version = PackageVersion;
        Children.Add(new TextBlock
        {
            Text = version + " · Windows x64", FontSize = 10.5, Foreground = new SolidColorBrush(Color.FromRgb(141, 135, 147)),
            HorizontalAlignment = HorizontalAlignment.Right, VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(0, 0, 42, 0)
        });
        CloseButton = CreateCloseButton("Close setup");
        CloseButton.HorizontalAlignment = HorizontalAlignment.Right;
        Children.Add(CloseButton);

        MouseLeftButtonDown += (_, e) =>
        {
            if (e.ChangedButton == MouseButton.Left && e.OriginalSource is not Button) Window.GetWindow(this)?.DragMove();
        };
    }

    internal static FrameworkElement CreateLogo() => (FrameworkElement)XamlReader.Parse("<Viewbox xmlns='http://schemas.microsoft.com/winfx/2006/xaml/presentation' Width='22' Height='22'><Canvas Width='24' Height='24'><Ellipse Canvas.Left='1.5' Canvas.Top='1.5' Width='21' Height='21' Fill='#8F85F0'/><Path Data='M7,14.5 C10.2,16.7 14.2,14.7 12,11.5 S9.8,8.2 12,7.2 S16,7.2 17,8.5' Stroke='#100D23' StrokeThickness='1.9' StrokeStartLineCap='Round' StrokeEndLineCap='Round'/></Canvas></Viewbox>");

    /// <summary>The same close button the main window uses: a 30px inset well with a thin muted cross.</summary>
    internal static Button CreateCloseButton(string name)
    {
        var button = new Button { Width = 30, Height = 30, Padding = new Thickness(0), Cursor = Cursors.Hand, Focusable = true, VerticalAlignment = VerticalAlignment.Center };
        button.Template = (ControlTemplate)XamlReader.Parse("<ControlTemplate xmlns='http://schemas.microsoft.com/winfx/2006/xaml/presentation' xmlns:x='http://schemas.microsoft.com/winfx/2006/xaml' TargetType='Button'><Grid><Border x:Name='Face' CornerRadius='9' Background='#171719' BorderBrush='Transparent' BorderThickness='2'/><Border CornerRadius='9' IsHitTestVisible='False'><Border.Background><LinearGradientBrush StartPoint='0,0' EndPoint='0,1'><GradientStop Color='#66000000' Offset='0'/><GradientStop Color='#00000000' Offset='0.22'/><GradientStop Color='#00000000' Offset='0.92'/><GradientStop Color='#10FFFFFF' Offset='1'/></LinearGradientBrush></Border.Background></Border><Path Data='M1,1 L9,9 M9,1 L1,9' Width='10' Height='10' Stretch='Uniform' Stroke='#B4AFB9' StrokeThickness='1.6' StrokeStartLineCap='Round' StrokeEndLineCap='Round' HorizontalAlignment='Center' VerticalAlignment='Center'/></Grid><ControlTemplate.Triggers><Trigger Property='IsMouseOver' Value='True'><Setter TargetName='Face' Property='Background' Value='#2A1F2A'/></Trigger><Trigger Property='IsKeyboardFocused' Value='True'><Setter TargetName='Face' Property='BorderBrush' Value='White'/></Trigger></ControlTemplate.Triggers></ControlTemplate>");
        System.Windows.Automation.AutomationProperties.SetName(button, name);
        return button;
    }
}
