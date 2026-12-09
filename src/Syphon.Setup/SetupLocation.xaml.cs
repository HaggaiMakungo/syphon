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
        for (var index = 0; index < Steps.Length; index++)
        {
            var done = active < 0 || index < active;
            var on = index == active;
            var badge = new Grid { Width = 20, Height = 20, VerticalAlignment = VerticalAlignment.Center };
            badge.Children.Add(new System.Windows.Shapes.Ellipse
            {
                Stroke = done ? null : new SolidColorBrush(on ? Color.FromRgb(188, 173, 255) : Color.FromRgb(111, 106, 120)),
                StrokeThickness = 1.5, Fill = done ? new SolidColorBrush(Color.FromArgb(0x40, 143, 133, 240)) : Brushes.Transparent
            });
            if (done)
                badge.Children.Add(new System.Windows.Shapes.Path
                {
                    Data = Geometry.Parse("M3.5,9 L7.5,12.5 L14,5.5"), Stroke = new SolidColorBrush(Color.FromRgb(188, 173, 255)), StrokeThickness = 1.8,
                    Stretch = Stretch.Uniform, Margin = new Thickness(5), StrokeStartLineCap = PenLineCap.Round, StrokeEndLineCap = PenLineCap.Round
                });
            var row = new StackPanel { Orientation = Orientation.Horizontal, Margin = new Thickness(0, 0, 0, 12) };
            row.Children.Add(badge);
            row.Children.Add(new TextBlock
            {
                Text = Steps[index].Label, FontSize = 12.5, Margin = new Thickness(12, 0, 0, 0), VerticalAlignment = VerticalAlignment.Center,
                Foreground = new SolidColorBrush(index <= (active < 0 ? Steps.Length : active) ? Color.FromRgb(238, 234, 242) : Color.FromRgb(180, 175, 185))
            });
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
        var home = finishing ? LeftActions : RightActions;
        if (InstallAction.Parent != home)
        {
            ((Panel)InstallAction.Parent).Children.Remove(InstallAction);
            home.Children.Add(InstallAction);
        }
        CancelAction.Visibility = step == 4 || step == 3 ? Visibility.Collapsed : Visibility.Visible;
        OpenApp.Visibility = step == 4 && !removing ? Visibility.Visible : Visibility.Collapsed;
        InstallAction.Visibility = step == 2 ? Visibility.Collapsed : Visibility.Visible;
        InstallAction.Style = (Style)FindResource(step == 4 && !removing ? "PillGhost" : "PillPrimary");
        ProgressTitle.Text = heading;
        LocationTitle.Text = maintenance ? heading : "Installation location";
        FinishTitle.Text = maintenance ? heading : "Installation complete";
        FinishDescription.Text = finishNote;
        if (removing)
            Rail.Set(["Confirm", "Removing", "Done"], 1);
        else
            Rail.Set(maintenance ? ["Manage", "Review", "Update", "Browser", "Finish"] : ["Welcome", "Location", "Install", "Browser", "Finish"], step);
    }
}
