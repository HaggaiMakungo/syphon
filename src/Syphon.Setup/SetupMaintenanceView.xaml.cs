using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
namespace Syphon.Setup;

public partial class SetupMaintenanceView : UserControl
{
    public SetupMaintenanceView() { InitializeComponent(); }
    internal ListBox InstalledCopies => Copies;
    internal Button RepairButton => RepairAction;
    internal Button UninstallButton => UninstallAction;
    internal Button ContinueAction => ContinueButton;
    internal Button CloseAction => CloseButton;
    private void DragChrome(object sender, MouseButtonEventArgs e)
    {
        if (e.ChangedButton == MouseButton.Left && e.OriginalSource is not Button)
            Window.GetWindow(this)?.DragMove();
    }
}
