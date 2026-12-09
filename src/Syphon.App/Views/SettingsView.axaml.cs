using Avalonia.Controls;
using Avalonia.Interactivity;
using Avalonia.Media;
using Avalonia.Platform.Storage;
using Syphon.App.Services;
using Syphon.App.Windows;

namespace Syphon.App.Views;

public partial class SettingsView : UserControl
{
    private sealed record DuplicateOption(string Id, string Label)
    {
        public override string ToString() => Label;
    }

    private static readonly DuplicateOption[] DuplicateChoices =
    [
        new("", "Ask every time"),
        new("existing", "Use existing download"),
        new("numbered", "Save a numbered copy"),
        new("replace", "Replace when complete")
    ];

    private static readonly int[] ConnectionChoices = [1, 2, 4, 8, 12, 16];
    private static readonly int[] ConcurrentChoices = [1, 2, 3, 4, 6, 8];
    private static readonly IBrush SavedBrush = SolidColorBrush.Parse("#6ee7b7");
    private static readonly IBrush ErrorBrush = SolidColorBrush.Parse("#ffb8c2");
    private static readonly IBrush MutedBrush = SolidColorBrush.Parse("#9e9aa8");

    private EngineHost? engine;
    private bool loading;

    public SettingsView()
    {
        InitializeComponent();
        PropertyChanged += (_, e) =>
        {
            if (e.Property == IsVisibleProperty && IsVisible)
                Avalonia.Threading.Dispatcher.UIThread.Post(() => PageScroll.Offset = default, Avalonia.Threading.DispatcherPriority.Background);
        };
        ConnectionsPerFileBox.ItemsSource = ConnectionChoices;
        ConcurrentDownloadsBox.ItemsSource = ConcurrentChoices;
        DuplicateActionBox.ItemsSource = DuplicateChoices;
    }

    public void SetBrowserStatus(string text, bool active)
    {
        BrowserBridgeStatusText.Text = text;
        BrowserBridgeStatusText.Foreground = active ? SavedBrush : MutedBrush;
    }

    public void Attach(EngineHost host)
    {
        if (engine is not null)
            engine.PreferencesChanged -= OnEnginePreferencesChanged;
        engine = host;
        engine.PreferencesChanged += OnEnginePreferencesChanged;
        SyncFromPreferences();
    }

    private void OnEnginePreferencesChanged() =>
        Avalonia.Threading.Dispatcher.UIThread.Post(SyncFromPreferences);

    private void SyncFromPreferences()
    {
        if (engine is null)
            return;

        loading = true;
        try
        {
            var prefs = engine.Preferences;
            SaveFolderText.Text = engine.EffectiveDownloadFolder;
            ToolTip.SetTip(SaveFolderText, engine.EffectiveDownloadFolder);
            ResetFolderButton.IsVisible = !string.IsNullOrWhiteSpace(prefs.SaveFolder);

            ShowCompletionToggle.IsChecked = prefs.ShowCompletionDialogs;
            MinimizeToTrayToggle.IsChecked = prefs.MinimizeToTray;
            SingleConnectionToggle.IsChecked = prefs.PreferSingleConnection;

            ConnectionsPerFileBox.SelectedItem = ConnectionChoices.Contains(prefs.MaximumConnectionsPerFile)
                ? prefs.MaximumConnectionsPerFile
                : ConnectionChoices.MinBy(c => Math.Abs(c - prefs.MaximumConnectionsPerFile));

            ConcurrentDownloadsBox.SelectedItem = ConcurrentChoices.Contains(prefs.MaximumConcurrentDownloads)
                ? prefs.MaximumConcurrentDownloads
                : ConcurrentChoices.MinBy(c => Math.Abs(c - prefs.MaximumConcurrentDownloads));

            SpeedLimitBox.Text = prefs.GlobalSpeedLimitKiB.ToString();
            DuplicateActionBox.SelectedItem = DuplicateChoices.FirstOrDefault(o => o.Id == prefs.DuplicateAction)
                ?? DuplicateChoices[0];
        }
        finally
        {
            loading = false;
        }
    }

    private async void OnChooseFolderClicked(object? sender, RoutedEventArgs e)
    {
        if (engine is null)
            return;

        var top = TopLevel.GetTopLevel(this);
        if (top is null)
            return;

        var folders = await top.StorageProvider.OpenFolderPickerAsync(new FolderPickerOpenOptions
        {
            Title = "Choose default download folder",
            AllowMultiple = false
        });

        var chosen = folders.FirstOrDefault()?.TryGetLocalPath();
        if (string.IsNullOrWhiteSpace(chosen))
            return;

        SaveUpdated(engine.Preferences with { SaveFolder = chosen }, "Default save folder updated.");
        SyncFromPreferences();
    }

    private void OnResetFolderClicked(object? sender, RoutedEventArgs e)
    {
        if (engine is null)
            return;

        SaveUpdated(engine.Preferences with { SaveFolder = null }, "Reset to system Downloads folder.");
        SyncFromPreferences();
    }

    private void OnToggleChanged(object? sender, RoutedEventArgs e)
    {
        if (loading || engine is null)
            return;

        var updated = engine.Preferences with
        {
            ShowCompletionDialogs = ShowCompletionToggle.IsChecked ?? true,
            MinimizeToTray = MinimizeToTrayToggle.IsChecked ?? false,
            PreferSingleConnection = SingleConnectionToggle.IsChecked ?? false
        };
        SaveUpdated(updated, "Preferences saved.");
    }

    private void OnPerformanceSelectionChanged(object? sender, SelectionChangedEventArgs e)
    {
        if (loading || engine is null)
            return;

        var perFile = ConnectionsPerFileBox.SelectedItem is int pf ? pf : engine.Preferences.MaximumConnectionsPerFile;
        var concurrent = ConcurrentDownloadsBox.SelectedItem is int mc ? mc : engine.Preferences.MaximumConcurrentDownloads;
        SaveUpdated(engine.Preferences with
        {
            MaximumConnectionsPerFile = perFile,
            MaximumConcurrentDownloads = concurrent
        }, "Transfer limits updated.");
    }

    private void OnDuplicateActionChanged(object? sender, SelectionChangedEventArgs e)
    {
        if (loading || engine is null)
            return;

        if (DuplicateActionBox.SelectedItem is DuplicateOption selected)
        {
            SaveUpdated(engine.Preferences with { DuplicateAction = selected.Id },
                "Duplicate download preference saved.");
        }
    }

    private void OnApplySpeedClicked(object? sender, RoutedEventArgs e)
    {
        if (engine is null)
            return;

        if (!long.TryParse(SpeedLimitBox.Text?.Trim(), out var kib) || kib < 0)
        {
            ShowStatus("Enter a non-negative whole number in KB/s (0 for unlimited).", isError: true);
            return;
        }

        SaveUpdated(engine.Preferences with { GlobalSpeedLimitKiB = kib },
            kib == 0 ? "Global speed limit removed." : $"Global speed limit set to {kib:N0} KB/s.");
    }

    private async void OnConnectBrowserClicked(object? sender, RoutedEventArgs e)
    {
        if (engine is null)
            return;

        var dialog = new BrowserConnectionDialog(engine);
        if (TopLevel.GetTopLevel(this) is Window { IsVisible: true } owner)
            await dialog.ShowDialog(owner);
        else
            dialog.Show();
    }

    private void SaveUpdated(AppPreferences updated, string confirmation)
    {
        if (engine is null)
            return;

        try
        {
            engine.ApplyPreferences(updated);
            ShowStatus(confirmation, isError: false);
        }
        catch (Exception ex)
        {
            ShowStatus(ex.Message, isError: true);
        }
    }

    private void ShowStatus(string message, bool isError)
    {
        StatusText.Text = message;
        StatusText.Foreground = isError ? ErrorBrush : SavedBrush;
        StatusText.IsVisible = true;
    }
}
