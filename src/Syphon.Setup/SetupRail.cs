using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Shapes;

namespace Syphon.Setup;

/// <summary>The recessed side rail that lists Setup's steps with ticks for finished ones.</summary>
public sealed class SetupRail : Border
{
    private readonly StackPanel items = new() { Margin = new Thickness(0) };

    public SetupRail()
    {
        Width = 128;
        CornerRadius = new CornerRadius(18);
        Background = new SolidColorBrush(Color.FromRgb(11, 11, 13));
        Padding = new Thickness(8, 10, 8, 10);
        Child = items;
    }

    public void Set(IReadOnlyList<string> labels, int current)
    {
        items.Children.Clear();
        for (var index = 0; index < labels.Count; index++)
        {
            var done = index < current;
            var on = index == current;
            var badge = new Grid { Width = 18, Height = 18, VerticalAlignment = VerticalAlignment.Center };
            badge.Children.Add(new Ellipse
            {
                Stroke = on ? null : new SolidColorBrush(done ? Color.FromArgb(0, 0, 0, 0) : Color.FromRgb(111, 106, 120)),
                StrokeThickness = 1.5,
                Fill = on ? new SolidColorBrush(Color.FromRgb(143, 133, 240)) : done ? new SolidColorBrush(Color.FromArgb(0x33, 143, 133, 240)) : Brushes.Transparent
            });
            if (done)
                badge.Children.Add(new Path
                {
                    Data = Geometry.Parse("M3.5,9 L7.5,12.5 L14,5.5"), Stroke = new SolidColorBrush(Color.FromRgb(188, 173, 255)),
                    StrokeThickness = 1.8, Stretch = Stretch.Uniform, Margin = new Thickness(4.5), StrokeStartLineCap = PenLineCap.Round, StrokeEndLineCap = PenLineCap.Round
                });
            else
                badge.Children.Add(new TextBlock
                {
                    Text = (index + 1).ToString(), FontSize = 10, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center,
                    Foreground = on ? new SolidColorBrush(Color.FromRgb(16, 13, 35)) : new SolidColorBrush(Color.FromRgb(180, 175, 185))
                });
            var row = new Grid();
            row.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            row.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            row.Children.Add(badge);
            var label = new TextBlock
            {
                Text = labels[index], FontSize = 11.5, FontWeight = FontWeights.Bold, Margin = new Thickness(9, 0, 0, 0), VerticalAlignment = VerticalAlignment.Center,
                TextWrapping = TextWrapping.Wrap,
                Foreground = new SolidColorBrush(on ? Color.FromRgb(228, 222, 252) : Color.FromRgb(180, 175, 185))
            };
            Grid.SetColumn(label, 1);
            row.Children.Add(label);
            items.Children.Add(new Border
            {
                MinHeight = 32, CornerRadius = new CornerRadius(12), Padding = new Thickness(10, 3, 6, 3), Margin = new Thickness(0, 0, 0, 4),
                Background = on ? new SolidColorBrush(Color.FromArgb(0x26, 143, 133, 240)) : Brushes.Transparent,
                Child = row
            });
        }
    }
}
