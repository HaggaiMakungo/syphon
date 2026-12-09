using Avalonia.Controls;
using Avalonia.VisualTree;
using Avalonia.Interactivity;
using Syphon.App.Services;
using Syphon.App.ViewModels;
using Syphon.App.Windows;

namespace Syphon.App.Views;

public partial class DownloadsView : UserControl
{
    private EngineHost? engine;
    private DownloadsViewModel? viewModel;
    private readonly Queue<Syphon.Engine.StoredDownload> pendingCompletions = new();
    private bool completionOpen;

    public event Action? FloatingTransfersRequested;
    public event Action? BrowserConnectionRequested;

    public DownloadsView()
    {
        InitializeComponent();
    }

    public void Attach(EngineHost host)
    {
        engine = host;
        if (viewModel is not null)
            viewModel.DownloadCompleted -= OnDownloadCompleted;

        viewModel = new DownloadsViewModel(host);
        viewModel.DownloadCompleted += OnDownloadCompleted;
        DataContext = viewModel;
        viewModel.Refresh();
    }

    private void OnDownloadCompleted(Syphon.Engine.StoredDownload task)
    {
        pendingCompletions.Enqueue(task);
        _ = ProcessCompletionQueueAsync();
    }

    private async Task ProcessCompletionQueueAsync()
    {
        if (completionOpen || engine is null)
            return;

        completionOpen = true;
        try
        {
            while (pendingCompletions.Count > 0)
            {
                var next = pendingCompletions.Dequeue();
                await ShowCompletionDialogAsync(next);
            }
        }
        finally
        {
            completionOpen = false;
        }
    }

    private async Task ShowCompletionDialogAsync(Syphon.Engine.StoredDownload task)
    {
        if (engine is null)
            return;

        var dialog = new CompletionDialog(engine, task);
        if (TopLevel.GetTopLevel(this) is Window { IsVisible: true } owner)
        {
            await dialog.ShowDialog(owner);
        }
        else
        {
            var closed = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            dialog.WindowStartupLocation = WindowStartupLocation.CenterScreen;
            dialog.Closed += (_, _) => closed.TrySetResult();
            dialog.Show();
            await closed.Task;
        }
    }

    public void RefreshTasks()
    {
        viewModel?.Refresh();
        var hero = viewModel?.Hero;
        HeroGraph.Show(hero?.History ?? [], hero is { IsRunning: true });
    }

    private void OnTwistClicked(object? sender, RoutedEventArgs e)
    {
        if (ItemFromSender(sender) is { } item)
            item.IsExpanded = !item.IsExpanded;
    }

    private void OnPasteHintClicked(object? sender, RoutedEventArgs e) => LinkBox.Focus();

    private void OnChipClicked(object? sender, RoutedEventArgs e)
    {
        if (viewModel is not null && (sender as Control)?.Tag is string filter)
            viewModel.SelectedFilter = filter;
    }

    private void OnTileTapped(object? sender, Avalonia.Input.TappedEventArgs e)
    {
        // Buttons and menus inside a tile handle their own clicks.
        if (e.Source is Avalonia.Visual source && source.FindAncestorOfType<Button>() is not null)
            return;
        if (viewModel is not null && ItemFromSender(sender) is { } item)
            viewModel.Pin(item);
    }

    private async void OnLinkKeyDown(object? sender, Avalonia.Input.KeyEventArgs e)
    {
        if (e.Key == Avalonia.Input.Key.Enter)
        {
            e.Handled = true;
            await OpenAddDownloadAsync();
        }
    }

    protected override Avalonia.Size ArrangeOverride(Avalonia.Size finalSize)
    {
        // The page title gives way when the window is at its smallest.
        TitleText.IsVisible = finalSize.Width >= 600;
        Classes.Set("compact", finalSize.Width < 600);
        HeroCard.Height = finalSize.Height < 330 ? 132 : 168;
        return base.ArrangeOverride(finalSize);
    }

    public void FocusSearch()
    {
        SearchBox.Focus();
        SearchBox.SelectAll();
    }

    public async Task OpenAddDownloadAsync()
    {
        if (engine is null)
            return;

        // A link pasted into the bar opens the dialog with it filled in.
        var pasted = LinkBox.Text?.Trim();
        LinkBox.Text = "";
        var dialog = new AddDownloadDialog(engine, string.IsNullOrEmpty(pasted) ? null : pasted);
        if (TopLevel.GetTopLevel(this) is Window owner)
            await dialog.ShowDialog<bool>(owner);
        else
            dialog.Show();

        viewModel?.Refresh();
    }

    private async void OnAddDownloadClicked(object? sender, RoutedEventArgs e) =>
        await OpenAddDownloadAsync();

    private void OnClearSearchClicked(object? sender, RoutedEventArgs e)
    {
        if (viewModel is not null)
            viewModel.SearchQuery = "";
        SearchBox.Focus();
    }

    private void OnClearFiltersClicked(object? sender, RoutedEventArgs e)
    {
        viewModel?.ClearFilters();
        SearchBox.Focus();
    }

    private void OnFloatingTransfersClicked(object? sender, RoutedEventArgs e) =>
        FloatingTransfersRequested?.Invoke();

    private void OnConnectBrowserClicked(object? sender, RoutedEventArgs e) =>
        BrowserConnectionRequested?.Invoke();

    private static DownloadItemViewModel? ItemFromSender(object? sender) =>
        (sender as Control)?.DataContext as DownloadItemViewModel;

    private async void OnRowPrimaryActionClicked(object? sender, RoutedEventArgs e)
    {
        if (viewModel is null || ItemFromSender(sender) is not { } item)
            return;

        if (!item.CanPause && item.CanReviewSpotify)
        {
            await OpenSpotifyReviewAsync(item);
            return;
        }

        await viewModel.RunPrimaryActionAsync(item);
    }

    private async void OnMenuReviewSpotifyClicked(object? sender, RoutedEventArgs e)
    {
        if (ItemFromSender(sender) is { } item && item.CanReviewSpotify)
            await OpenSpotifyReviewAsync(item);
    }

    private async Task OpenSpotifyReviewAsync(DownloadItemViewModel item)
    {
        if (engine is null || item.SpotifyCollectionId is not Guid collectionId)
            return;

        var dialog = new SpotifyReviewDialog(engine, collectionId);
        if (TopLevel.GetTopLevel(this) is Window { IsVisible: true } owner)
            await dialog.ShowDialog(owner);
        else
            dialog.Show();

        viewModel?.Refresh();
    }

    private async void OnMenuDetailsClicked(object? sender, RoutedEventArgs e)
    {
        if (ItemFromSender(sender) is { } item)
            await ShowCompletionDialogAsync(item.Task);
    }

    private void OnMenuOpenClicked(object? sender, RoutedEventArgs e)
    {
        if (viewModel is not null && ItemFromSender(sender) is { } item)
            viewModel.OpenFile(item);
    }

    private void OnMenuOpenFolderClicked(object? sender, RoutedEventArgs e)
    {
        if (viewModel is not null && ItemFromSender(sender) is { } item)
            viewModel.OpenFolder(item);
    }

    private async void OnMenuPauseClicked(object? sender, RoutedEventArgs e)
    {
        if (viewModel is not null && ItemFromSender(sender) is { } item)
            await viewModel.PauseAsync(item);
    }

    private void OnMenuResumeClicked(object? sender, RoutedEventArgs e)
    {
        if (viewModel is not null && ItemFromSender(sender) is { } item)
            viewModel.Resume(item);
    }

    private async void OnMenuRestartClicked(object? sender, RoutedEventArgs e)
    {
        if (viewModel is null || ItemFromSender(sender) is not { } item)
            return;

        var confirm = new ConfirmDialog(
            "Restart download",
            $"Restart \"{item.Filename}\"?",
            "Existing partial progress will be discarded and downloaded again from the beginning.",
            "Restart");

        var accepted = TopLevel.GetTopLevel(this) is Window owner
            ? await confirm.ShowDialog<bool>(owner)
            : false;

        if (accepted)
            viewModel.Restart(item);
    }

    private async void OnMenuRemoveClicked(object? sender, RoutedEventArgs e)
    {
        if (viewModel is null || ItemFromSender(sender) is not { } item)
            return;

        var confirm = new ConfirmDialog(
            "Remove download",
            $"Remove \"{item.Filename}\" from the list?",
            "Completed files stay on disk where you saved them.",
            "Remove",
            checkboxLabel: item.CanOpen ? null : "Also delete unfinished partial files",
            isDestructive: true);

        var accepted = TopLevel.GetTopLevel(this) is Window owner
            ? await confirm.ShowDialog<bool>(owner)
            : false;

        if (accepted)
            await viewModel.RemoveAsync(item, deletePartial: confirm.CheckboxChecked);
    }
}
