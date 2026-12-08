using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;

namespace Syphon.Setup;

public partial class SetupLocation : UserControl
{
    public SetupLocation() => InitializeComponent();

    internal void ShowStage(int step, bool removing, bool cancelled, bool maintenance, string heading, string finishNote)
    {
        LocationBody.Visibility = step == 1 ? Visibility.Visible : Visibility.Collapsed;
        InstallBody.Visibility = step == 2 ? Visibility.Visible : Visibility.Collapsed;
        BrowserBody.Visibility = step == 3 ? Visibility.Visible : Visibility.Collapsed;
        FinishBody.Visibility = step == 4 ? Visibility.Visible : Visibility.Collapsed;
        CancelledBody.Visibility = cancelled ? Visibility.Visible : Visibility.Collapsed;
        StageRail.Visibility = cancelled || removing ? Visibility.Collapsed : Visibility.Visible;
        StageActions.Visibility = cancelled ? Visibility.Collapsed : Visibility.Visible;
        BackAction.Visibility = step == 1 ? Visibility.Visible : Visibility.Collapsed;
        InstallAction.Visibility = step == 2 ? Visibility.Collapsed : Visibility.Visible;
        CancelAction.Visibility = step == 4 ? Visibility.Collapsed : Visibility.Visible;
        ProgressTitle.Text = heading;
        LocationTitle.Text = maintenance ? heading : "Installation location";
        FinishTitle.Text = maintenance ? heading : "Installation complete";
        FinishDescription.Text = finishNote;
        StageItems.Visibility = removing ? Visibility.Collapsed : Visibility.Visible;
        for (var index = 0; index < StageItems.Children.Count; index++)
        {
            var item = (Border)StageItems.Children[index];
            item.Background = index == step ? new SolidColorBrush(Color.FromRgb(41, 39, 47)) : Brushes.Transparent;
            ((TextBlock)item.Child).Foreground = index == step
                ? new SolidColorBrush(Color.FromRgb(196, 184, 255)) : new SolidColorBrush(Color.FromRgb(238, 234, 242));
        }
    }
}
