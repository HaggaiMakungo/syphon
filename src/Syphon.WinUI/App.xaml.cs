using System;
using System.Drawing;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Threading.Tasks;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Syphon.Core;
using Syphon.Engine;
using Windows.Graphics;
using Forms = System.Windows.Forms;

namespace Syphon.WinUI;

public partial class App : Application
{
    private DesktopSession? session;
    public App() => InitializeComponent();

    protected override async void OnLaunched(LaunchActivatedEventArgs args)
    {
        string[] command = Environment.GetCommandLineArgs();
        bool smoke = command.Length == 4 && command[1] == "--smoke";
        string directory = smoke
            ? Path.Combine(Path.GetTempPath(), "Syphon.WinUI.Smoke", Guid.NewGuid().ToString("N"))
            : Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Syphon.WinUI");
        try
        {
            session = await DesktopSession.OpenAsync(directory);
            session.Show();
            if (smoke)
            {
                await session.RunSmokeAsync(directory, new Uri(command[3]));
                File.WriteAllText(command[2], "PASS main window, floating window, tray hide/restore/exit, transfer bytes, and reopened coordinator.");
                Directory.Delete(directory, recursive: true);
                Exit();
            }
        }
        catch (Exception ex)
        {
            if (smoke)
            {
                File.WriteAllText(command[2], ex.ToString());
                Environment.ExitCode = 1;
                if (session is not null) await session.CloseAsync();
                Exit();
                return;
            }
            var failure = new Window { Title = "Syphon WinUI startup" };
            failure.Content = new TextBlock { Text = ex.Message, TextWrapping = TextWrapping.Wrap, Margin = new Thickness(24) };
            failure.Activate();
        }
    }
}

internal sealed class DesktopSession
{
    private readonly DownloadCoordinator coordinator;
    private readonly Window main = new() { Title = "Syphon · WinUI" };
    private readonly ListView queue = new();
    private readonly DispatcherTimer refresh = new() { Interval = TimeSpan.FromMilliseconds(350) };
    private readonly Forms.ContextMenuStrip trayMenu = new();
    private readonly Forms.ToolStripMenuItem openMenu;
    private readonly Forms.NotifyIcon tray;
    private readonly Icon icon;
    private readonly TextBlock status = new() { TextWrapping = TextWrapping.Wrap };
    private Window? floating;
    private TextBlock? floatingStatus;
    private Guid? floatingId;
    private StoredDownload[] last = [];
    private bool exiting;
    private bool allowClose;

    private DesktopSession(DownloadCoordinator coordinator)
    {
        this.coordinator = coordinator;
        var content = new StackPanel { Padding = new Thickness(24), Spacing = 12 };
        content.Children.Add(new TextBlock { Text = "Downloads", FontSize = 28 });
        var actions = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        actions.Children.Add(Action("New download", AddAsync));
        actions.Children.Add(Action("Pause / resume selected", ToggleAsync));
        actions.Children.Add(Action("Floating monitor", () => { ShowFloating(SelectedId); return Task.CompletedTask; }));
        actions.Children.Add(Action("Exit Syphon", ConfirmExitAsync));
        content.Children.Add(actions);
        content.Children.Add(status);
        content.Children.Add(queue);
        main.Content = content;
        main.AppWindow.Resize(new SizeInt32(760, 500));

        icon = new Icon(Path.Combine(AppContext.BaseDirectory, "syphon_windows.ico"));
        openMenu = new Forms.ToolStripMenuItem("Open Syphon", null, (_, _) => OnUi(Show));
        trayMenu.Items.Add(openMenu);
        trayMenu.Items.Add("Exit Syphon", null, (_, _) => OnUi(async () => await ExecuteAsync(ConfirmExitAsync)));
        tray = new Forms.NotifyIcon { Icon = icon, Text = "Syphon WinUI", ContextMenuStrip = trayMenu, Visible = true };
        tray.DoubleClick += (_, _) => OnUi(Show);
        main.AppWindow.Closing += (_, args) =>
        {
            if (allowClose) return;
            args.Cancel = true;
            if (!exiting) main.AppWindow.Hide();
        };
        refresh.Tick += (_, _) => Refresh();
        refresh.Start();
        Refresh();
    }

    internal static async Task<DesktopSession> OpenAsync(string directory)
    {
        var coordinator = await DownloadCoordinator.OpenAsync(directory);
        try { return new DesktopSession(coordinator); }
        catch { await coordinator.DisposeAsync(); throw; }
    }

    private Guid? SelectedId => (queue.SelectedItem as Row)?.Id;
    internal void Show()
    {
        if (exiting) return;
        if (main.AppWindow.Presenter is Microsoft.UI.Windowing.OverlappedPresenter presenter &&
            presenter.State == Microsoft.UI.Windowing.OverlappedPresenterState.Minimized) presenter.Restore();
        main.AppWindow.Show();
        main.Activate();
    }

    private void OnUi(Action action) => main.DispatcherQueue.TryEnqueue(() => action());

    private Button Action(string label, Func<Task> run)
    {
        var button = new Button { Content = label };
        button.Click += async (_, _) => await ExecuteAsync(run);
        return button;
    }

    private async Task ExecuteAsync(Func<Task> run)
    {
        if (exiting) return;
        try { await run(); }
        catch (Exception ex) { status.Text = ex.Message; }
    }

    private async Task AddAsync()
    {
        var address = new TextBox { Header = "Download URL", PlaceholderText = "https://example.com/file.zip" };
        var name = new TextBox { Header = "Filename" };
        var form = new StackPanel { Spacing = 12 };
        form.Children.Add(address);
        form.Children.Add(name);
        var dialog = new ContentDialog
        {
            XamlRoot = queue.XamlRoot, Title = "New download", Content = form,
            PrimaryButtonText = "Add to queue", CloseButtonText = "Cancel"
        };
        dialog.PrimaryButtonClick += (_, args) =>
        {
            try
            {
                string filename = name.Text.Trim();
                DownloadCoordinator.ValidateBrowserFilename(filename);
                var url = new Uri(address.Text.Trim(), UriKind.Absolute);
                string destination = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), "Downloads", filename);
                var added = coordinator.Add(url, destination);
                Refresh();
                queue.SelectedItem = queue.Items.OfType<Row>().FirstOrDefault(row => row.Id == added.Id);
            }
            catch (Exception ex)
            {
                args.Cancel = true;
                dialog.Title = ex.Message;
            }
        };
        await dialog.ShowAsync();
    }

    private async Task ToggleAsync()
    {
        if (SelectedId is not Guid id) return;
        var task = coordinator.Get(id);
        if (task.State is DownloadState.Queued or DownloadState.Paused or DownloadState.Failed or DownloadState.Cancelled)
            coordinator.Resume(id);
        else if (task.State is DownloadState.Starting or DownloadState.Downloading or DownloadState.RetryWaiting or DownloadState.Assembling or DownloadState.Publishing)
            await coordinator.PauseAsync(id);
        Refresh();
    }

    private void Refresh()
    {
        if (exiting) return;
        var snapshots = coordinator.GetTasks();
        if (!last.SequenceEqual(snapshots))
        {
            Guid? selected = SelectedId;
            queue.ItemsSource = snapshots.Select(task => new Row(task.Id, Describe(task))).ToArray();
            queue.SelectedItem = queue.Items.OfType<Row>().FirstOrDefault(row => row.Id == selected);
            last = snapshots;
        }
        if (floatingStatus is not null)
            floatingStatus.Text = snapshots.FirstOrDefault(task => task.Id == floatingId) is { } selectedTask
                ? Describe(selectedTask) : "Select a download to monitor.";
    }

    private static string Describe(StoredDownload task) =>
        $"{Path.GetFileName(task.Destination)} · {task.State} · {task.Received:N0} bytes";

    private void ShowFloating(Guid? id)
    {
        floatingId = id;
        if (floating is null)
        {
            var monitor = new Window { Title = "Syphon · Floating monitor" };
            floating = monitor;
            floatingStatus = new TextBlock { Margin = new Thickness(20), TextWrapping = TextWrapping.Wrap };
            monitor.Content = floatingStatus;
            monitor.AppWindow.Resize(new SizeInt32(360, 170));
            if (monitor.AppWindow.Presenter is Microsoft.UI.Windowing.OverlappedPresenter presenter)
                presenter.IsAlwaysOnTop = true;
            monitor.Closed += (_, _) => { floating = null; floatingStatus = null; };
        }
        Refresh();
        floating.Activate();
    }

    private async Task ConfirmExitAsync()
    {
        Show();
        var dialog = new ContentDialog
        {
            XamlRoot = queue.XamlRoot, Title = "Exit Syphon?",
            Content = "Transfers stop until you reopen Syphon. Saved progress stays on disk.",
            PrimaryButtonText = "Exit Syphon", CloseButtonText = "Keep running"
        };
        if (await dialog.ShowAsync() == ContentDialogResult.Primary) await CloseAsync();
    }

    internal async Task CloseAsync()
    {
        if (exiting) return;
        exiting = true;
        refresh.Stop();
        tray.Visible = false;
        tray.Dispose();
        trayMenu.Dispose();
        icon.Dispose();
        try { await coordinator.DisposeAsync(); }
        finally
        {
            floating?.Close();
            allowClose = true;
            main.Close();
        }
    }

    internal async Task RunSmokeAsync(string directory, Uri fixture)
    {
        Check(main.AppWindow.IsVisible && tray.Visible, "Main window and tray startup");
        string destination = Path.Combine(directory, "fixture.txt");
        var task = coordinator.Add(fixture, destination);
        ShowFloating(task.Id);
        Check(floating?.AppWindow.IsVisible == true && floatingStatus?.Text.Contains("fixture.txt") == true, "Floating window uses coordinator snapshot");
        floating!.Close();
        Check(floating is null, "Floating window closes independently");

        Check(PostMessage(WinRT.Interop.WindowNative.GetWindowHandle(main), 0x0010, 0, 0), "Post Windows close request");
        for (int i = 0; i < 80 && main.AppWindow.IsVisible; i++) await Task.Delay(25);
        Check(!main.AppWindow.IsVisible && tray.Visible, "Windows close hides to tray");

        coordinator.Resume(task.Id);
        await coordinator.WaitForIdleAsync(task.Id).WaitAsync(TimeSpan.FromSeconds(15));
        Check(coordinator.Get(task.Id).State == DownloadState.Completed &&
            File.ReadAllText(destination) == "Syphon WinUI smoke fixture\n", "Transfer completed while hidden with exact fixture bytes");

        openMenu.PerformClick();
        for (int i = 0; i < 80 && !main.AppWindow.IsVisible; i++) await Task.Delay(25);
        Check(main.AppWindow.IsVisible, "Tray Open restores the main window");
        await CloseAsync();
        Check(!tray.Visible, "Explicit exit removes tray icon");
        await using var reopened = await DownloadCoordinator.OpenAsync(directory);
        Check(reopened.Get(task.Id).State == DownloadState.Completed, "Coordinator reopens with completed task intact");
    }

    private static void Check(bool condition, string check)
    {
        if (!condition) throw new InvalidOperationException("Smoke check failed: " + check);
    }

    [DllImport("user32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool PostMessage(nint hwnd, uint message, nint wParam, nint lParam);

    private sealed record Row(Guid Id, string Description)
    {
        public override string ToString() => Description;
    }
}
