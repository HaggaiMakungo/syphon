using System.Globalization;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Data;
namespace Syphon.Setup;

public sealed class SetupBoolToVisibility : IValueConverter
{
    public static readonly SetupBoolToVisibility Instance = new();
    public object Convert(object value, Type targetType, object parameter, CultureInfo culture) => value is true ? Visibility.Visible : Visibility.Collapsed;
    public object ConvertBack(object value, Type targetType, object parameter, CultureInfo culture) => throw new NotSupportedException();
}

public partial class SetupMaintenanceView : UserControl
{
    public SetupMaintenanceView()
    {
        InitializeComponent();
        Rail.Set(["Manage", "Review", "Update", "Browser", "Finish"], 0);
        Copies.SelectionChanged += (_, _) =>
        {
            var installed = Copies.SelectedItem?.GetType().GetProperty("Version")?.GetValue(Copies.SelectedItem) as string;
            InstalledNote.Text = string.IsNullOrWhiteSpace(installed) ? "" : $"Installed: {installed} · Package: {SetupHeader.PackageVersion}";
        };
    }
    internal ListBox InstalledCopies => Copies;
    internal Button RepairButton => RepairAction;
    internal Button UninstallButton => UninstallAction;
    internal Button ContinueAction => ContinueButton;
    internal Button CloseAction => Header.CloseButton;
    internal Button CancelAction => CancelButton;
}
