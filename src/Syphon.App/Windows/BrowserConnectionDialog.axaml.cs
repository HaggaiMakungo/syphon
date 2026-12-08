using Avalonia.Controls;
using Avalonia.Interactivity;
using Avalonia.Media;
using Syphon.App.Services;

namespace Syphon.App.Windows;

public partial class BrowserConnectionDialog : DialogWindow
{
    private static readonly IBrush SuccessBrush = SolidColorBrush.Parse("#c2baff");
    private static readonly IBrush ErrorBrush = SolidColorBrush.Parse("#ffb8c2");

    private readonly EngineHost engine;
    private readonly string? extensionFolder;
    private bool selectedEdge;

    // Required for XAML runtime loader (AVLN3001).
    public BrowserConnectionDialog() : this(new EngineHost()) { }

    public BrowserConnectionDialog(EngineHost engine)
    {
        this.engine = engine;
        InitializeComponent();
        extensionFolder = FindExtensionFolder();

        if (extensionFolder is not null)
        {
            FolderPathText.Text = extensionFolder;
            ToolTip.SetTip(FolderPathText, extensionFolder);
        }
        else
        {
            FolderPathText.Text = "Extension folder not found next to Syphon.";
            OpenFolderButton.IsEnabled = false;
            CopyFolderButton.IsEnabled = false;
        }

        UpdateBrowserSelection();
    }

    private static string? FindExtensionFolder()
    {
        var bundled = Path.Combine(AppContext.BaseDirectory, "extensions");
        if (File.Exists(Path.Combine(bundled, "manifest.json")))
            return bundled;

        for (var dir = new DirectoryInfo(AppContext.BaseDirectory); dir is not null; dir = dir.Parent)
        {
            var candidate = Path.Combine(dir.FullName, "extensions", "syphon");
            if (File.Exists(Path.Combine(candidate, "manifest.json")))
                return candidate;
        }
        return null;
    }

    private void UpdateBrowserSelection()
    {
        var browser = selectedEdge ? "Edge" : "Chrome";
        var address = selectedEdge ? "edge://extensions" : "chrome://extensions";

        StepsTitle.Text = $"{browser} setup";
        Step1Text.Text = $"1. Open {address} in your browser.";
        AddressText.Text = address;

        ChromeButton.Classes.Set("weave-primary", !selectedEdge);
        ChromeButton.Classes.Set("weave-matte", selectedEdge);
        EdgeButton.Classes.Set("weave-primary", selectedEdge);
        EdgeButton.Classes.Set("weave-matte", !selectedEdge);
    }

    private void OnChromeClicked(object? sender, RoutedEventArgs e)
    {
        selectedEdge = false;
        FeedbackText.IsVisible = false;
        UpdateBrowserSelection();
    }

    private void OnEdgeClicked(object? sender, RoutedEventArgs e)
    {
        selectedEdge = true;
        FeedbackText.IsVisible = false;
        UpdateBrowserSelection();
    }

    private async void OnCopyAddressClicked(object? sender, RoutedEventArgs e) =>
        await CopyAsync(AddressText.Text ?? "", "Extensions page address copied.");

    private async void OnCopyFolderClicked(object? sender, RoutedEventArgs e)
    {
        if (extensionFolder is not null)
            await CopyAsync(extensionFolder, "Extension folder path copied.");
    }

    private void OnOpenFolderClicked(object? sender, RoutedEventArgs e)
    {
        if (extensionFolder is null)
            return;

        try
        {
            engine.RevealInFolder(extensionFolder);
            ShowFeedback("Opened extension folder.", isError: false);
        }
        catch (Exception ex)
        {
            ShowFeedback(ex.Message, isError: true);
        }
    }

    private async Task CopyAsync(string value, string confirmation)
    {
        try
        {
            if (Clipboard is null)
                return;
            await Clipboard.SetTextAsync(value);
            ShowFeedback(confirmation, isError: false);
        }
        catch (Exception ex)
        {
            ShowFeedback(ex.Message, isError: true);
        }
    }

    private void ShowFeedback(string message, bool isError)
    {
        FeedbackText.Text = message;
        FeedbackText.Foreground = isError ? ErrorBrush : SuccessBrush;
        FeedbackText.IsVisible = true;
    }

    private void OnCloseClicked(object? sender, RoutedEventArgs e) => Close();
}
