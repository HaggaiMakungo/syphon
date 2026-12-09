using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.ApplicationLifetimes;
using Avalonia.Markup.Xaml;
using Avalonia.Platform;
using Syphon.App.Services;
using Syphon.App.Windows;

namespace Syphon.App;

public partial class App : Application
{
    private readonly EngineHost engine = new();
    private IClassicDesktopStyleApplicationLifetime? desktopLifetime;
    private MainWindow? mainWindow;
    private BrowserIntegrationService? browserBridge;
    private TrayIcon? trayIcon;

    public override void Initialize() => AvaloniaXamlLoader.Load(this);

    public override void OnFrameworkInitializationCompleted()
    {
        if (ApplicationLifetime is IClassicDesktopStyleApplicationLifetime desktop)
        {
            desktopLifetime = desktop;
            var window = new MainWindow(engine);
            mainWindow = window;

            var startInBackground = Program.StartupArgs.Any(a =>
                string.Equals(a, "--background", StringComparison.OrdinalIgnoreCase) ||
                string.Equals(a, "--startup", StringComparison.OrdinalIgnoreCase));

            if (startInBackground)
                desktop.ShutdownMode = ShutdownMode.OnExplicitShutdown;
            else
                desktop.MainWindow = window;

            desktop.ShutdownRequested += OnShutdownRequested;

            InitializeTrayIcon(desktop, window);
            var initTask = InitializeEngineAsync(window);

            var pipeOverride = ParsePipeArg(Program.StartupArgs);
            browserBridge = new BrowserIntegrationService(engine, window, initTask, pipeOverride);
            window.UpdateBrowserStatus(browserBridge.StatusText, browserBridge.IsListening);
        }
        base.OnFrameworkInitializationCompleted();
    }

    private void RestoreMainWindow()
    {
        if (desktopLifetime is not null && mainWindow is not null)
            desktopLifetime.MainWindow ??= mainWindow;
        mainWindow?.RestoreFromTray();
    }

    private static string? ParsePipeArg(string[] args)
    {
        for (var i = 0; i < args.Length - 1; i++)
        {
            if (string.Equals(args[i], "--browser-pipe", StringComparison.OrdinalIgnoreCase))
                return args[i + 1];
        }
        return null;
    }

    private void InitializeTrayIcon(IClassicDesktopStyleApplicationLifetime desktop, MainWindow mainWindow)
    {
        var showItem = new NativeMenuItem("Show Syphon");
        showItem.Click += (_, _) => RestoreMainWindow();

        var floatingItem = new NativeMenuItem("Show floating transfers");
        floatingItem.Click += (_, _) => mainWindow.ShowFloatingTransfers();

        var pauseAllItem = new NativeMenuItem("Pause all");
        pauseAllItem.Click += async (_, _) =>
        {
            try { await engine.PauseAllAsync(); }
            catch { /* Engine disposal or transient state during shutdown */ }
        };

        var resumeAllItem = new NativeMenuItem("Resume all");
        resumeAllItem.Click += (_, _) => engine.ResumeAll();

        var quitItem = new NativeMenuItem("Quit");
        quitItem.Click += (_, _) =>
        {
            mainWindow.ForceQuit();
            desktop.Shutdown();
        };

        var menu = new NativeMenu();
        menu.Items.Add(showItem);
        menu.Items.Add(floatingItem);
        menu.Items.Add(new NativeMenuItemSeparator());
        menu.Items.Add(pauseAllItem);
        menu.Items.Add(resumeAllItem);
        menu.Items.Add(new NativeMenuItemSeparator());
        menu.Items.Add(quitItem);

        using var iconStream = AssetLoader.Open(new Uri("avares://Syphon/Assets/syphon-app.ico"));
        trayIcon = new TrayIcon
        {
            Icon = new WindowIcon(iconStream),
            ToolTipText = "Syphon",
            Menu = menu,
            IsVisible = true
        };
        trayIcon.Clicked += (_, _) => RestoreMainWindow();

        TrayIcon.SetIcons(this, new TrayIcons { trayIcon });
    }

    private async Task InitializeEngineAsync(MainWindow mainWindow)
    {
        await engine.InitializeAsync();
        mainWindow.NotifyEngineReady();
    }

    private void OnShutdownRequested(object? sender, ShutdownRequestedEventArgs e)
    {
        trayIcon?.Dispose();
        trayIcon = null;
        if (browserBridge is not null)
        {
            browserBridge.CloseActivePrompts();
            Task.Run(() => browserBridge.DisposeAsync().AsTask()).Wait(TimeSpan.FromSeconds(2));
            browserBridge = null;
        }
        Task.Run(() => engine.DisposeAsync().AsTask()).GetAwaiter().GetResult();
    }
}
