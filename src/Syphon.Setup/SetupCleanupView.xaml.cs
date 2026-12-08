using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
namespace Syphon.Setup;

public partial class SetupCleanupView : UserControl
{
    public SetupCleanupView() { InitializeComponent(); }
    internal Button CleanupButton => CleanupAction;
    internal Button ContinueAction => ContinueButton;
    internal Button CloseAction => CloseButton;
    internal void ShowEntries(IEnumerable<CleanupRegistration> entries)
    {
        Entries.ItemsSource = entries.Select(entry => new {
            Title = string.IsNullOrWhiteSpace(entry.Version) ? entry.Description : "Syphon " + entry.Version,
            Location = entry.Root
        }).ToArray();
    }
    internal void ShowReceipt(int count)
    {
        Review.Visibility = Visibility.Collapsed;
        Receipt.Visibility = Visibility.Visible;
        Failure.Visibility = Visibility.Collapsed;
        RemovedCount.Text = $"{count} broken {(count == 1 ? "record" : "records")} removed";
        ContinueButton.Focus();
    }
    internal void ShowError(string message)
    {
        Failure.Text = message;
        Failure.Visibility = Visibility.Visible;
    }
    private void DragChrome(object sender, MouseButtonEventArgs e)
    {
        if (e.ChangedButton == MouseButton.Left && e.OriginalSource is not Button)
            Window.GetWindow(this)?.DragMove();
    }
}
