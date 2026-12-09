using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;

namespace Syphon.Setup;

public partial class SetupLocation : UserControl
{
    private const double RingLength = Math.PI * 48 / 6; // circle diameter 48 at stroke 6, in stroke-width units

    public SetupLocation()
    {
        InitializeComponent();
        ProgressValue.ValueChanged += (_, _) => UpdateRing();
        UpdateRing();
    }

    internal Button CloseAction => Header.CloseButton;

    private void UpdateRing()
    {
        var fraction = Math.Clamp(ProgressValue.Value / 100, 0, 1);
        Ring.StrokeDashArray = new DoubleCollection { fraction * RingLength, RingLength + 1 };
        UpdateTasks(ProgressValue.Value);
    }

    private static readonly (string Label, double Done)[] Steps =
        [("Copying program files", 35), ("Registering the browser connection", 85), ("Creating shortcuts", 100)];

    // The checklist mirrors overall progress; it does not report separate engine phases.
    private void UpdateTasks(double value)
    {
        Tasks.Children.Clear();
        var active = Array.FindIndex(Steps, step => value < step.Done);
        var lav = Color.FromRgb(143, 133, 240);
        for (var index = 0; index < Steps.Length; index++)
        {
            var done = active < 0 || index < active;
            var on = index == active;
            var badge = new Grid { Width = 16, Height = 16, VerticalAlignment = VerticalAlignment.Center };
            if (done)
            {
                badge.Children.Add(new System.Windows.Shapes.Ellipse { Fill = new SolidColorBrush(lav) });
                badge.Children.Add(new System.Windows.Shapes.Path
                {
                    Data = Geometry.Parse("M3.5,9 L7.5,12.5 L14,5.5"), Stroke = new SolidColorBrush(Color.FromRgb(16, 13, 35)), StrokeThickness = 1.8,
                    Stretch = Stretch.Uniform, Margin = new Thickness(4), StrokeStartLineCap = PenLineCap.Round, StrokeEndLineCap = PenLineCap.Round
                });
            }
            else if (on)
            {
                badge.Children.Add(new System.Windows.Shapes.Ellipse { Stroke = new SolidColorBrush(Color.FromArgb(0x22, 255, 255, 255)), StrokeThickness = 2, Margin = new Thickness(1) });
                var arc = new System.Windows.Shapes.Path
                {
                    Data = Geometry.Parse("M8,1 A7,7 0 0 1 15,8"), Stroke = new SolidColorBrush(lav), StrokeThickness = 2, StrokeStartLineCap = PenLineCap.Round,
                    RenderTransformOrigin = new Point(.5, .5), RenderTransform = new RotateTransform()
                };
                arc.RenderTransform.BeginAnimation(RotateTransform.AngleProperty, new System.Windows.Media.Animation.DoubleAnimation(0, 360, TimeSpan.FromSeconds(.9)) { RepeatBehavior = System.Windows.Media.Animation.RepeatBehavior.Forever });
                badge.Children.Add(arc);
            }
            else
                badge.Children.Add(new System.Windows.Shapes.Ellipse { Stroke = new SolidColorBrush(Color.FromRgb(111, 106, 120)), StrokeThickness = 1.5 });
            var row = new StackPanel { Orientation = Orientation.Horizontal, Margin = new Thickness(0, 0, 0, 7), Height = 30 };
            row.Children.Add(badge);
            row.Children.Add(new TextBlock
            {
                Text = Steps[index].Label, FontSize = 12, Margin = new Thickness(10, 0, 0, 0), VerticalAlignment = VerticalAlignment.Center,
                Foreground = new SolidColorBrush(done || on ? Color.FromRgb(238, 234, 242) : Color.FromRgb(180, 175, 185))
            });
            row.Margin = new Thickness(2, 0, 0, 7);
            Tasks.Children.Add(row);
        }
    }

    internal void ShowStage(int step, bool removing, bool cancelled, bool maintenance, string heading, string finishNote)
    {
        LocationBody.Visibility = step == 1 ? Visibility.Visible : Visibility.Collapsed;
        InstallBody.Visibility = step == 2 ? Visibility.Visible : Visibility.Collapsed;
        BrowserBody.Visibility = step == 3 ? Visibility.Visible : Visibility.Collapsed;
        FinishBody.Visibility = step == 4 ? Visibility.Visible : Visibility.Collapsed;
        CancelledBody.Visibility = cancelled ? Visibility.Visible : Visibility.Collapsed;
        StageActions.Visibility = cancelled ? Visibility.Collapsed : Visibility.Visible;
        CancelledActions.Visibility = cancelled ? Visibility.Visible : Visibility.Collapsed;
        BackAction.Visibility = step == 1 ? Visibility.Visible : Visibility.Collapsed;
        SkipAction.Visibility = step == 3 ? Visibility.Visible : Visibility.Collapsed;
        var finishing = step == 4 && !removing;
        CancelAction.Visibility = step == 1 || (step == 2 && !removing) || (removing && step != 4) ? Visibility.Visible : Visibility.Collapsed;
        FinishClose.Visibility = finishing ? Visibility.Visible : Visibility.Collapsed;
        OpenApp.Visibility = finishing ? Visibility.Visible : Visibility.Collapsed;
        InstallingAction.Visibility = step == 2 && !removing ? Visibility.Visible : Visibility.Collapsed;
        ConnectAction.Visibility = step == 3 && !removing ? Visibility.Visible : Visibility.Collapsed;
        InstallAction.Visibility = step == 2 || finishing || (step == 3 && !removing) ? Visibility.Collapsed : Visibility.Visible;
        ProgressTitle.Text = heading;
        LocationTitle.Text = maintenance ? heading : "Installation location";
        FinishTitle.Text = maintenance ? heading : "Installation complete";
        FinishDescription.Text = finishNote;
        if (removing)
            Rail.Set(["Confirm removal", "Removing", "Done"], 1);
        else
            Rail.Set(maintenance ? ["Manage", "Review", "Update", "Browser", "Finish"] : ["Welcome", "Location", "Install", "Browser", "Finish"], cancelled ? 2 : step);
    }
}
