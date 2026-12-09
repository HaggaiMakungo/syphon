using System.Collections.ObjectModel;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Controls.Shapes;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Threading;
using Syphon.App.Floating;
using Syphon.App.Services;

namespace Syphon.App.Windows;

public partial class FloatingTransfersWindow : Window
{
    private const double ExpandedHeight = 300, CompactHeight = 120;
    private static readonly TimeSpan UndoWindow = TimeSpan.FromSeconds(4);

    private readonly IFloatingSource source;
    private readonly FloatingTransferList list = new(DateTimeOffset.UtcNow);
    private readonly ObservableCollection<FloatingRowModel> rows = [];
    private readonly List<double> totalHistory = [];
    private readonly DispatcherTimer timer;
    private readonly DispatcherTimer toastTimer;
    private FloatingSnapshot snapshot = new([], new(0, 0, 0, 0, false, 0, 0), []);
    private Action? toastAction;
    private Guid? selectedId;
    private bool compact;
    private bool syncing;

    public bool AllowClose { get; set; }
    public event Action? OpenDownloadsRequested;

    // Required for the XAML runtime loader (AVLN3001).
    public FloatingTransfersWindow() : this(new EngineFloatingSource(new EngineHost())) { }

    public FloatingTransfersWindow(EngineHost engine) : this(new EngineFloatingSource(engine)) { }

    public FloatingTransfersWindow(IFloatingSource source)
    {
        this.source = source;
        InitializeComponent();
        TransferList.ItemsSource = rows;
        TransferList.SelectionChanged += OnSelectionChanged;
        for (var i = 0; i < 12; i++)
            Dots.Children.Add(new Ellipse
            {
                Width = 4, Height = 4, Fill = new SolidColorBrush(Color.Parse("#2affffff")),
                HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center
            });

        timer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(500) };
        timer.Tick += (_, _) => Refresh();
        toastTimer = new DispatcherTimer { Interval = UndoWindow };
        toastTimer.Tick += (_, _) => HideToast();

        PropertyChanged += (_, e) =>
        {
            if (e.Property != IsVisibleProperty)
                return;
            if (IsVisible)
            {
                Refresh();
                timer.Start();
            }
            else
            {
                timer.Stop();
            }
        };
        Closing += (_, e) =>
        {
            if (AllowClose)
                return;
            e.Cancel = true;
            Hide();
        };
    }

    public void Refresh()
    {
        snapshot = list.Update(source.GetTasks(), DateTimeOffset.UtcNow);
        totalHistory.Add(snapshot.Summary.BytesPerSecond);
        if (totalHistory.Count > FloatingTransferList.HistoryLength)
            totalHistory.RemoveAt(0);

        SyncRows();
        Render();

        if (snapshot.NewlyFinished.LastOrDefault() is { } finished)
            ShowToast($"Finished {finished.Name}", "Open", () => Try(() => source.OpenFile(finished.Destination)));
    }

    // Updates rows in place: rebuilding the list would drop hover and keyboard focus twice a second.
    private void SyncRows()
    {
        syncing = true;
        for (var i = rows.Count - 1; i >= 0; i--)
            if (snapshot.Rows.All(r => r.Id != rows[i].Id))
                rows.RemoveAt(i);

        for (var i = 0; i < snapshot.Rows.Count; i++)
        {
            var next = snapshot.Rows[i];
            var existing = rows.FirstOrDefault(r => r.Id == next.Id);
            if (existing is null)
            {
                rows.Insert(i, new FloatingRowModel(next));
                continue;
            }
            existing.Update(next);
            var at = rows.IndexOf(existing);
            if (at != i)
                rows.Move(at, i);
        }

        var selected = rows.FirstOrDefault(r => r.Id == selectedId) ?? rows.FirstOrDefault();
        selectedId = selected?.Id;
        if (!ReferenceEquals(TransferList.SelectedItem, selected))
            TransferList.SelectedItem = selected;
        syncing = false;
    }

    private void OnSelectionChanged(object? sender, SelectionChangedEventArgs e)
    {
        if (syncing || TransferList.SelectedItem is not FloatingRowModel row)
            return;
        selectedId = row.Id;
        Render();
    }

    private TransferRow? Selected => snapshot.Rows.FirstOrDefault(r => r.Id == selectedId);

    private void Render()
    {
        var summary = snapshot.Summary;
        var nothing = snapshot.Rows.Count == 0;
        Full.IsVisible = !compact && !nothing;
        Empty.IsVisible = !compact && nothing;
        Mini.IsVisible = compact;

        if (Empty.IsVisible)
        {
            var any = summary.FinishedCount > 0;
            EmptyTick.IsVisible = any;
            EmptyTitle.Text = any ? "All transfers finished" : "No transfers";
            EmptyDetail.IsVisible = any;
            EmptyDetail.Text = $"{summary.FinishedCount} file{(summary.FinishedCount == 1 ? "" : "s")} · {TransferText.Size(summary.FinishedBytes)}";
        }

        if (compact)
        {
            RenderStrip(summary);
            return;
        }

        if (Selected is not { } row)
        {
            RenderReason(null);
            return;
        }

        var done = row.Kind == TransferKind.Done;
        Headline.Text = row.Headline;
        Headline.Foreground = Brush(done ? "#bcadff" : row.Kind == TransferKind.Paused ? "#b4afb9" : "#f2eff5");
        SelectedName.Text = row.Name;
        Meta.Text = row.Meta;
        Graph.Show(row.History, 0.1, done || row.Kind == TransferKind.Paused);
        Graph.Opacity = done ? 0.5 : 1;
        RenderReason(row.Problem);
    }

    private void RenderStrip(FloatingSummary summary)
    {
        MiniGraph.Show(totalHistory.ToArray(), 0.15, false);
        MiniTick.IsVisible = summary.AllDone;
        MiniWarnDot.IsVisible = summary.Attention > 0;
        MiniTotal.Text = summary.AllDone ? "All done" : TransferText.Speed(summary.BytesPerSecond);
        MiniCount.Text = summary.AllDone
            ? $"{summary.FinishedCount} finished · {TransferText.Size(summary.FinishedBytes)}"
            : $"{summary.Active} active" + (summary.Queued > 0 ? $" · {summary.Queued} queued" : "");
        MiniAttention.IsVisible = summary.Attention > 0;
        MiniAttention.Text = $"{summary.Attention} need{(summary.Attention == 1 ? "s" : "")} attention";
    }

    private void RenderReason(TransferProblem? problem)
    {
        Reason.IsVisible = problem is not null;
        Detail.IsVisible = problem is null;
        if (problem is null)
            return;
        ReasonIcon.Data = problem.Icon switch
        {
            ProblemIcon.Network => FloatingIcons.Network,
            ProblemIcon.Link => FloatingIcons.Link,
            ProblemIcon.Disk => FloatingIcons.Disk,
            _ => FloatingIcons.Alert
        };
        ReasonTitle.Text = problem.Title;
        ReasonText.Text = problem.Text;
        ToolTip.SetTip(ReasonText, problem.Text);
        ReasonRetry.IsVisible = problem.Action != ProblemAction.None;
        ReasonRetryText.Text = problem.Action switch
        {
            ProblemAction.RetryNow => "Retry now",
            ProblemAction.Restart => "Restart",
            _ => "Retry"
        };
    }

    private static SolidColorBrush Brush(string color) => new(Color.Parse(color));

    private static TransferRow? RowOf(object? sender) => ((sender as Control)?.DataContext as FloatingRowModel)?.Row;

    private async void OnRowPrimaryClicked(object? sender, RoutedEventArgs e)
    {
        if (RowOf(sender) is { } row)
            await RunPrimaryAsync(row);
    }

    private async void OnReasonRetryClicked(object? sender, RoutedEventArgs e)
    {
        if (Selected is { } row)
            await RunPrimaryAsync(row);
    }

    private async Task RunPrimaryAsync(TransferRow row)
    {
        try
        {
            switch (row.Kind)
            {
                case TransferKind.Done:
                    source.OpenFile(row.Destination);
                    break;
                case TransferKind.Failed:
                    source.RetryFailed(row.Id);
                    break;
                case TransferKind.Retrying:
                    // A waiting worker ignores Resume, so stop it first.
                    await source.PauseAsync(row.Id);
                    source.Resume(row.Id);
                    break;
                case TransferKind.Queued:
                    source.StartNext(row.Id);
                    ShowToast($"{row.Name} starts next");
                    break;
                case TransferKind.Paused:
                    if (row.RestartRequired)
                        source.Restart(row.Id);
                    else
                        source.Resume(row.Id);
                    break;
                default:
                    await source.PauseAsync(row.Id);
                    break;
            }
        }
        catch (Exception ex)
        {
            ShowToast(ex.Message);
        }
        Refresh();
    }

    private void OnRowFolderClicked(object? sender, RoutedEventArgs e)
    {
        if (RowOf(sender) is { } row)
            Try(() => source.Reveal(row.Destination));
    }

    private void OnReasonFolderClicked(object? sender, RoutedEventArgs e)
    {
        if (Selected is { } row)
            Try(() => source.Reveal(row.Destination));
    }

    private void OnRowRemoveClicked(object? sender, RoutedEventArgs e)
    {
        if (RowOf(sender) is not { } row)
            return;

        list.Hide(row.Id);
        if (row.Kind != TransferKind.Done)
        {
            // The download is only removed once the chance to undo has passed.
            var pending = new DispatcherTimer { Interval = UndoWindow };
            pending.Tick += async (_, _) =>
            {
                pending.Stop();
                try
                {
                    await source.RemoveAsync(row.Id);
                }
                catch (Exception ex)
                {
                    list.Restore(row.Id);
                    ShowToast(ex.Message);
                }
                Refresh();
            };
            pending.Start();
            ShowToast($"Removed {row.Name}", "Undo", () =>
            {
                pending.Stop();
                list.Restore(row.Id);
                selectedId = row.Id;
                Refresh();
            });
        }
        Refresh();
    }

    private void ShowToast(string text, string? action = null, Action? run = null)
    {
        if (compact)
            return;
        ToastText.Text = text;
        ToolTip.SetTip(ToastText, text);
        ToastButton.IsVisible = action is not null;
        ToastButton.Content = action;
        toastAction = run;
        Toast.IsVisible = true;
        toastTimer.Stop();
        toastTimer.Start();
    }

    private void HideToast()
    {
        toastTimer.Stop();
        Toast.IsVisible = false;
        toastAction = null;
    }

    private void OnToastButtonClicked(object? sender, RoutedEventArgs e)
    {
        var run = toastAction;
        HideToast();
        run?.Invoke();
    }

    private void Try(Action action)
    {
        try { action(); }
        catch (Exception ex) { ShowToast(ex.Message); }
    }

    private void OnOpenDownloadsFolderClicked(object? sender, RoutedEventArgs e) => Try(source.OpenDownloadsFolder);

    private void OnOpenSyphonClicked(object? sender, RoutedEventArgs e) => OpenDownloadsRequested?.Invoke();

    private void OnFooterPointerPressed(object? sender, PointerPressedEventArgs e)
    {
        if (e.GetCurrentPoint(this).Properties.IsLeftButtonPressed)
            BeginMoveDrag(e);
    }

    private void OnCollapseClicked(object? sender, RoutedEventArgs e)
    {
        compact = !compact;
        Shell.Height = compact ? CompactHeight : ExpandedHeight;
        // Keep the footer where it is, so the button stays under the pointer.
        var shift = (int)Math.Round((ExpandedHeight - CompactHeight) * RenderScaling);
        Position = Position.WithY(Position.Y + (compact ? shift : -shift));
        CollapseIcon.Data = compact ? FloatingIcons.ChevronDown : FloatingIcons.ChevronUp;
        var label = compact ? "Expand" : "Collapse";
        ToolTip.SetTip(CollapseButton, label);
        AutomationProperties.SetName(CollapseButton, label);
        if (compact)
            HideToast();
        Render();
    }

    private void OnPinClicked(object? sender, RoutedEventArgs e)
    {
        Topmost = !Topmost;
        PinButton.Classes.Set("on", Topmost);
    }

    private void OnCloseClicked(object? sender, RoutedEventArgs e) => Hide();
}
