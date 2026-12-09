using System.Windows.Controls;
namespace Syphon.Setup;

public partial class SetupWelcome : UserControl
{
    public SetupWelcome()
    {
        InitializeComponent();
        Rail.Set(["Welcome", "Location", "Install", "Browser", "Finish"], 0);
    }
    internal Button ContinueAction => ContinueButton;
    internal Button CloseAction => Header.CloseButton;
    internal Button CancelAction => CancelButton;
}
