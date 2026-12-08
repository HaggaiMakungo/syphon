using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;

namespace Syphon.Setup;

public partial class SetupUninstallView : UserControl
{
    public SetupUninstallView() => InitializeComponent();

    private void DragChrome(object sender, MouseButtonEventArgs e)
    {
        if (e.ChangedButton == MouseButton.Left)
            Window.GetWindow(this)?.DragMove();
    }
}
