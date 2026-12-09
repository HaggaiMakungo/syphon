using System.Reflection;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Imaging;

namespace Syphon.Setup;

/// <summary>Crown header bar: logo, title, version and the close button. Dragging it moves the window.</summary>
public sealed class SetupHeader : Grid
{
    public Button CloseButton { get; }

    public SetupHeader()
    {
        Height = 36;
        Margin = new Thickness(0, 0, 0, 6);
        Background = Brushes.Transparent;
        var left = new StackPanel { Orientation = Orientation.Horizontal, Margin = new Thickness(8, 0, 0, 0), VerticalAlignment = VerticalAlignment.Center };
        left.Children.Add(new Image { Source = new BitmapImage(new Uri("pack://application:,,,/Syphon.Setup;component/Brand/lavender.png")), Width = 22, Height = 20 });
        left.Children.Add(new TextBlock { Text = "Syphon Setup", FontSize = 12.5, FontWeight = FontWeights.Bold, Margin = new Thickness(9, 0, 0, 0), VerticalAlignment = VerticalAlignment.Center, Foreground = new SolidColorBrush(Color.FromRgb(238, 234, 242)) });
        Children.Add(left);
        var version = (Assembly.GetEntryAssembly()?.GetCustomAttribute<AssemblyInformationalVersionAttribute>()?.InformationalVersion ?? "Beta").Split('+')[0];
        Children.Add(new TextBlock
        {
            Text = version + " · Windows x64", FontSize = 10.5, Foreground = new SolidColorBrush(Color.FromRgb(141, 135, 147)),
            HorizontalAlignment = HorizontalAlignment.Right, VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(0, 0, 42, 0)
        });
        CloseButton = new Button { Style = (Style)Application.Current.FindResource("SetupCloseButton"), Background = Brushes.Transparent, Padding = new Thickness(0), Content = "×" };
        System.Windows.Automation.AutomationProperties.SetName(CloseButton, "Close setup");
        var well = new SetupWovenWell { Width = 28, Height = 28, CornerRadius = new CornerRadius(9), Padding = new Thickness(2), HorizontalAlignment = HorizontalAlignment.Right, Child = CloseButton };
        Children.Add(well);
        MouseLeftButtonDown += (_, e) =>
        {
            if (e.ChangedButton == MouseButton.Left && e.OriginalSource is not Button) Window.GetWindow(this)?.DragMove();
        };
    }
}
