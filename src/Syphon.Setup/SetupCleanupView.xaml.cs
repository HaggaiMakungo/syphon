using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
namespace Syphon.Setup;

public partial class SetupCleanupView : UserControl
{
    public SetupCleanupView() { InitializeComponent(); Rail.Set(["Review", "Clean up", "Finish"], 0); }
    internal Button CleanupButton => CleanupAction;
    internal Button ContinueAction => ContinueButton;
    internal Button SkipButton => SkipAction;
    internal Button CloseAction => Header.CloseButton;
    internal Button CancelAction => CancelButton;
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
        Rail.Set(["Review", "Clean up", "Finish"], 2);
        Failure.Visibility = Visibility.Collapsed;
        RemovedCount.Text = $"Cleaned {count} broken setup {(count == 1 ? "entry" : "entries")}. No folders or personal files were deleted. Other installations and development connections were left intact.";
        ContinueButton.Focus();
    }
    internal void ShowError(string message)
    {
        Failure.Text = message;
        Failure.Visibility = Visibility.Visible;
    }
}
