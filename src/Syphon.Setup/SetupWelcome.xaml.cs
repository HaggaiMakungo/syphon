using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
namespace Syphon.Setup;

public partial class SetupWelcome : UserControl
{
    public SetupWelcome() { InitializeComponent(); }
    internal Button ContinueAction => ContinueButton;
    internal Button CloseAction => CloseButton;
    private void DragChrome(object sender, MouseButtonEventArgs e)
    {
        if (e.ChangedButton == MouseButton.Left && e.OriginalSource is not Button)
            Window.GetWindow(this)?.DragMove();
    }
}
