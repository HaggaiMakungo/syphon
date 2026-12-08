using Avalonia.Interactivity;

namespace Syphon.App.Windows;

public partial class ConfirmDialog : DialogWindow
{
    public bool CheckboxChecked => OptionCheckBox.IsVisible && (OptionCheckBox.IsChecked ?? false);

    // Required for XAML runtime loader (AVLN3001).
    public ConfirmDialog() : this("Confirm", "Are you sure?", "Confirm this action.", "Confirm") { }

    public ConfirmDialog(
        string title,
        string headline,
        string message,
        string confirmLabel,
        string? checkboxLabel = null,
        bool isDestructive = false)
    {
        InitializeComponent();
        Title = title;
        HeadlineText.Text = headline;
        MessageText.Text = message;
        ConfirmButton.Content = confirmLabel;

        if (!string.IsNullOrWhiteSpace(checkboxLabel))
        {
            OptionCheckBox.Content = checkboxLabel;
            OptionCheckBox.IsVisible = true;
        }

        if (isDestructive)
        {
            ConfirmButton.Classes.Remove("weave-primary");
            ConfirmButton.Classes.Add("weave-danger");
        }
    }

    private void OnCancelClicked(object? sender, RoutedEventArgs e) => Close(false);

    private void OnConfirmClicked(object? sender, RoutedEventArgs e) => Close(true);
}
