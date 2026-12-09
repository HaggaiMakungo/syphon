using System.Windows;
using System.Windows.Controls;

namespace Syphon.Setup;

public partial class SetupUninstallView : UserControl
{
    public SetupUninstallView()
    {
        InitializeComponent();
        Rail.Set(["Confirm", "Removing", "Done"], 0);
        IsVisibleChanged += (_, _) => Rail.Set(["Confirm", "Removing", "Done"], Result.Visibility == Visibility.Visible ? 2 : 0);
    }

    internal Button CloseButton => Header.CloseButton;
}
