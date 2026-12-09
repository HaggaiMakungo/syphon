using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.ApplicationLifetimes;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Media;
using Avalonia.Threading;
using Syphon.App.Services;
using Syphon.Core;

namespace Syphon.App.Windows;

public partial class MainWindow : Window
{
    private static readonly Geometry MaximizeGeometry =
        Geometry.Parse("M 1,1 H 9 V 9 H 1 Z");

    private static readonly Geometry RestoreGeometry =
        Geometry.Parse("M 2.5,1 H 9 V 7.5 M 1,3 H 7.5 V 9 H 1 Z");

    private readonly EngineHost engine;
    private readonly DispatcherTimer refreshTimer;
    private readonly FloatingTransfersWindow floatingTransfers;
    private bool allowClose;
    private bool promptOpen;

    public MainWindow() : this(new EngineHost()) { }

    public MainWindow(EngineHost engine)
    {
        this.engine = engine;
        InitializeComponent();
        DownloadsPage.Attach(engine);
        SettingsPage.Attach(engine);
        HelpPage.Attach(engine);

        floatingTransfers = new FloatingTransfersWindow(engine);
        floatingTransfers.OpenDownloadsRequested += () =>
        {
            SelectPage(0);
            RestoreFromTray();
        };
        DownloadsPage.FloatingTransfersRequested += ToggleFloatingTransfers;
        DownloadsPage.BrowserConnectionRequested += async () => await ShowBrowserConnectionDialogAsync();

        PropertyChanged += OnWindowPropertyChanged;
        KeyDown += OnMainKeyDown;
        Closing += OnMainClosing;
        Closed += (_, _) =>
        {
            refreshTimer?.Stop();
            floatingTransfers.AllowClose = true;
            floatingTransfers.Close();
            if (Application.Current?.ApplicationLifetime is IClassicDesktopStyleApplicationLifetime
                {
                    ShutdownMode: ShutdownMode.OnExplicitShutdown
                } desktop)
            {
                desktop.Shutdown();
            }
        };

        refreshTimer = new DispatcherTimer(TimeSpan.FromMilliseconds(250), DispatcherPriority.Normal, (_, _) =>
        {
            DownloadsPage.RefreshTasks();
        });
        refreshTimer.Start();
    }

    public void NotifyEngineReady() => Dispatcher.UIThread.Post(() =>
    {
        DownloadsPage.RefreshTasks();
        floatingTransfers.Refresh();
    });

    public void UpdateBrowserStatus(string text, bool active) => Dispatcher.UIThread.Post(() =>
    {
        SettingsPage.SetBrowserStatus(text, active);
    });

    public void ToggleFloatingTransfers()
    {
        if (floatingTransfers.IsVisible)
            floatingTransfers.Hide();
        else
            ShowFloatingTransfers();
    }

    public void ShowFloatingTransfers()
    {
        floatingTransfers.Refresh();
        if (!floatingTransfers.IsVisible)
        {
            floatingTransfers.WindowStartupLocation = WindowStartupLocation.Manual;
            // The window is 518 x 348 including the margin that holds its shadow.
            floatingTransfers.Position = new PixelPoint(
                Position.X + (int)((Width - 510) * RenderScaling),
                Position.Y + (int)((Height - 356) * RenderScaling));
            floatingTransfers.Show();
        }
        floatingTransfers.Activate();
    }

    public async Task ShowBrowserConnectionDialogAsync()
    {
        var dialog = new BrowserConnectionDialog(engine);
        if (IsVisible)
            await dialog.ShowDialog(this);
        else
            dialog.Show();
    }

    public void ForceQuit()
    {
        allowClose = true;
        floatingTransfers.AllowClose = true;
        floatingTransfers.Close();
        Close();
    }

    private bool HasActiveDownloads()
    {
        var tasks = engine.Coordinator?.GetTasks() ?? [];
        return tasks.Any(t => t.State is DownloadState.Queued or DownloadState.Starting or DownloadState.Downloading or DownloadState.Pausing or DownloadState.RetryWaiting or DownloadState.Assembling or DownloadState.Publishing);
    }

    private async void OnMainClosing(object? sender, WindowClosingEventArgs e)
    {
        if (allowClose)
            return;

        if (engine.Preferences.MinimizeToTray)
        {
            e.Cancel = true;
            Hide();
            return;
        }

        if (!HasActiveDownloads())
            return;

        e.Cancel = true;
        if (promptOpen)
            return;

        promptOpen = true;
        try
        {
            var confirm = new ConfirmDialog(
                "Active downloads",
                "Quit Syphon while downloads are running?",
                "Active downloads will be paused safely and can be resumed the next time you open Syphon.",
                "Quit Syphon",
                isDestructive: true);

            if (await confirm.ShowDialog<bool>(this))
            {
                allowClose = true;
                Close();
            }
        }
        finally
        {
            promptOpen = false;
        }
    }

    public void RestoreFromTray()
    {
        if (Application.Current?.ApplicationLifetime is IClassicDesktopStyleApplicationLifetime desktop &&
            desktop.MainWindow is null)
        {
            desktop.MainWindow = this;
        }
        if (!IsVisible)
            Show();
        if (WindowState == WindowState.Minimized)
            WindowState = WindowState.Normal;
        Activate();
    }

    private void OnWindowPropertyChanged(object? sender, AvaloniaPropertyChangedEventArgs e)
    {
        if (e.Property != WindowStateProperty)
            return;

        var maximized = WindowState == WindowState.Maximized;
        RootSurface.CornerRadius = maximized ? new CornerRadius(0) : new CornerRadius(26);
        RootSurface.BorderThickness = maximized ? new Thickness(0) : new Thickness(1);
        RootSurface.Padding = maximized ? new Thickness(0) : new Thickness(10);
        MaximizeRestoreIcon.Data = maximized ? RestoreGeometry : MaximizeGeometry;
    }

    private async void OnMainKeyDown(object? sender, KeyEventArgs e)
    {
        if (!e.KeyModifiers.HasFlag(KeyModifiers.Control))
            return;

        if (e.Key == Key.N)
        {
            e.Handled = true;
            SelectPage(0);
            await DownloadsPage.OpenAddDownloadAsync();
        }
        else if (e.Key == Key.F)
        {
            e.Handled = true;
            SelectPage(0);
            DownloadsPage.FocusSearch();
        }
    }

    private void OnTitleBarPointerPressed(object? sender, PointerPressedEventArgs e)
    {
        if (e.GetCurrentPoint(this).Properties.IsLeftButtonPressed)
            BeginMoveDrag(e);
    }

    private void OnTitleBarDoubleTapped(object? sender, TappedEventArgs e) => ToggleMaximized();

    private void OnMinimizeClicked(object? sender, RoutedEventArgs e)
    {
        if (engine.Preferences.MinimizeToTray)
            Hide();
        else
            WindowState = WindowState.Minimized;
    }

    private void OnMaximizeRestoreClicked(object? sender, RoutedEventArgs e) => ToggleMaximized();

    private void OnCloseClicked(object? sender, RoutedEventArgs e) => Close();

    private void ToggleMaximized() =>
        WindowState = WindowState == WindowState.Maximized ? WindowState.Normal : WindowState.Maximized;

    private void OnNavDownloadsClicked(object? sender, RoutedEventArgs e) => SelectPage(0);

    private void OnNavSettingsClicked(object? sender, RoutedEventArgs e) => SelectPage(1);

    private void OnNavHelpClicked(object? sender, RoutedEventArgs e) => SelectPage(2);

    private void SelectPage(int index)
    {
        NavDownloads.Classes.Set("selected", index == 0);
        NavSettings.Classes.Set("selected", index == 1);
        NavHelp.Classes.Set("selected", index == 2);

        DownloadsPage.IsVisible = index == 0;
        SettingsPage.IsVisible = index == 1;
        HelpPage.IsVisible = index == 2;
    }

    private void OnResizePointerPressed(object? sender, PointerPressedEventArgs e)
    {
        if (WindowState != WindowState.Normal || !e.GetCurrentPoint(this).Properties.IsLeftButtonPressed)
            return;

        if (sender is Control { Tag: string tag } && Enum.TryParse<WindowEdge>(tag, out var edge))
            BeginResizeDrag(edge, e);
    }
}
