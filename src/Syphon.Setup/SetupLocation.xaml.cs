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
        CancelAction.Visibility = step == 4 ? Visibility.Collapsed : Visibility.Visible;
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
