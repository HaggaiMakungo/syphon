using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Media;
using Avalonia.Threading;
using Syphon.App.Services;
using Syphon.App.ViewModels;
using Syphon.Core;
using Syphon.Engine;

namespace Syphon.App.Windows;

public sealed record FloatingQueueRow(
    Guid Id,
    string PercentText,
    string Filename,
    string StateText,
    bool IsPausable,
    IBrush AccentBrush,
    Geometry ActionIconGeometry,
    string ActionTooltip);

public partial class FloatingTransfersWindow : Window
{
    private static readonly Geometry CollapseGeometry = Geometry.Parse("M 2,8 L 6,4 L 10,8");
    private static readonly Geometry ExpandGeometry = Geometry.Parse("M 2,4 L 6,8 L 10,4");
    private static readonly Geometry QueueUpGeometry = Geometry.Parse("M 1,7 L 5,3 L 9,7");
    private static readonly Geometry QueueDownGeometry = Geometry.Parse("M 1,3 L 5,7 L 9,3");
    private static readonly Geometry PauseGeometry = Geometry.Parse("M 3,2 V 11 M 10,2 V 11");
    private static readonly Geometry PlayGeometry = Geometry.Parse("M 3,2 L 11,6.5 L 3,11 Z");
    private static readonly IBrush LavenderBrush = SolidColorBrush.Parse("#8f85f0");
    private static readonly IBrush LavenderSoftBrush = SolidColorBrush.Parse("#c2baff");
    private static readonly IBrush MutedAccentBrush = SolidColorBrush.Parse("#6b6778");
    private static readonly IBrush TextPrimary = SolidColorBrush.Parse("#eeeaf2");

    private readonly EngineHost engine;
    private readonly DispatcherTimer timer;
    private readonly List<double> samples = [];
    private readonly ScaleTransform progressScale = new(0, 1);
    private Guid? trackedId;
    private StoredDownload? currentTask;
    private bool expanded = true;
    private bool queueExpanded = true;

    public bool AllowClose { get; set; }
    public event Action? OpenDownloadsRequested;

    // Required for XAML runtime loader (AVLN3001).
    public FloatingTransfersWindow() : this(new EngineHost()) { }

    public FloatingTransfersWindow(EngineHost engine)
    {
        this.engine = engine;
        InitializeComponent();
        TrackFill.RenderTransform = progressScale;

        timer = new DispatcherTimer(TimeSpan.FromMilliseconds(500), DispatcherPriority.Normal, (_, _) => Refresh());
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
        var tasks = engine.Coordinator?.GetTasks() ?? [];
        var remainingQueue = tasks
            .Where(t => t.State is DownloadState.Downloading or DownloadState.Starting or DownloadState.Assembling or DownloadState.Publishing or DownloadState.Queued or DownloadState.RetryWaiting or DownloadState.Paused)
            .ToArray();

        var active = remainingQueue.FirstOrDefault(t =>
                t.State is DownloadState.Downloading or DownloadState.Starting or DownloadState.Assembling or DownloadState.Publishing or DownloadState.Queued or DownloadState.RetryWaiting)
            ?? remainingQueue.FirstOrDefault();

        currentTask = active;
        if (active is null)
        {
            trackedId = null;
            samples.Clear();
            FilenameText.Text = "No active transfers";
            StatusText.Text = "Start a download to track live progress here.";
            BytesText.Text = "";
            PercentText.Text = "0%";
            RingArc.SweepAngle = 0;
            RingArc.Stroke = MutedAccentBrush;
            TrackFill.IsVisible = false;
            PlayPauseButton.IsEnabled = false;
            PlayPauseIcon.Data = PlayGeometry;
            FolderButton.IsEnabled = false;
            RibbonSection.IsVisible = false;
            QueueSection.IsVisible = false;
            QueueList.ItemsSource = null;
            return;
        }

        if (trackedId != active.Id)
        {
            trackedId = active.Id;
            samples.Clear();
        }

        var isRunning = active.State is DownloadState.Downloading or DownloadState.Starting or DownloadState.Assembling or DownloadState.Publishing;
        var isPausable = active.State is DownloadState.Queued or DownloadState.Starting or DownloadState.Downloading or DownloadState.RetryWaiting or DownloadState.Assembling;

        if (isRunning)
        {
            samples.Add(Math.Max(0, active.BytesPerSecond));
            if (samples.Count > 30)
                samples.RemoveAt(0);
        }

        var denominator = active.Total ?? active.EstimatedTotal ?? 0;
        var fraction = denominator > 0 ? Math.Clamp((double)active.Received / denominator, 0, 1) : 0;
        var pct = (int)Math.Floor(fraction * 100);

        FilenameText.Text = active.Filename;
        PercentText.Text = $"{pct}%";
        RingArc.SweepAngle = Math.Clamp(fraction * 360.0, 0, 360);
        RingArc.Stroke = isRunning ? LavenderBrush : MutedAccentBrush;

        TrackFill.IsVisible = fraction > 0;
        TrackFill.Background = isRunning ? LavenderBrush : MutedAccentBrush;
        progressScale.ScaleX = fraction;

        var etaText = BuildEtaText(active, denominator);
        var stateLabel = active.State == DownloadState.RetryWaiting ? "Retry waiting" : active.State.ToString();
        StatusText.Text = string.IsNullOrEmpty(etaText) ? stateLabel : $"{stateLabel} · {etaText}";

        BytesText.Text = denominator > 0
            ? $"{DownloadItemViewModel.FormatBytes(active.Received)} of {DownloadItemViewModel.FormatBytes(denominator)}"
            : $"{DownloadItemViewModel.FormatBytes(active.Received)} downloaded";

        PlayPauseButton.IsEnabled = true;
        PlayPauseIcon.Data = isPausable ? PauseGeometry : PlayGeometry;
        ToolTip.SetTip(PlayPauseButton, isPausable ? "Pause download" : "Resume download");
        FolderButton.IsEnabled = !string.IsNullOrWhiteSpace(active.Destination);

        SpeedValueText.Text = $"{DownloadItemViewModel.FormatBytes(active.BytesPerSecond)}/s";
        RibbonSection.IsVisible = expanded && isRunning;
        if (RibbonSection.IsVisible)
            RedrawSparkline();

        var others = remainingQueue.Where(t => t.Id != active.Id).Take(6).ToArray();
        if (others.Length > 0)
        {
            QueueSection.IsVisible = true;
            QueueHeaderText.Text = $"{others.Length} more {(others.Length == 1 ? "download" : "downloads")}";
            QueueList.ItemsSource = others.Select(CreateQueueRow).ToArray();
        }
        else
        {
            QueueSection.IsVisible = false;
            QueueList.ItemsSource = null;
        }
    }

    private static FloatingQueueRow CreateQueueRow(StoredDownload task)
    {
        var denom = task.Total ?? task.EstimatedTotal ?? 0;
        var pct = denom > 0 ? (int)Math.Floor(Math.Clamp((double)task.Received / denom, 0, 1) * 100) : 0;
        var pausable = task.State is DownloadState.Queued or DownloadState.Starting or DownloadState.Downloading or DownloadState.RetryWaiting or DownloadState.Assembling;
        var active = task.State is DownloadState.Downloading or DownloadState.Starting or DownloadState.Assembling or DownloadState.Publishing or DownloadState.Queued or DownloadState.RetryWaiting;
        return new FloatingQueueRow(
            task.Id,
            $"{pct}%",
            task.Filename,
            task.State == DownloadState.RetryWaiting ? "Retry waiting" : task.State.ToString(),
            pausable,
            active ? LavenderBrush : MutedAccentBrush,
            pausable ? PauseGeometry : PlayGeometry,
            pausable ? "Pause" : "Resume");
    }

    private static string BuildEtaText(StoredDownload task, long total)
    {
        if (task.State != DownloadState.Downloading || task.BytesPerSecond <= 1 || total <= task.Received)
            return "";

        var seconds = Math.Max(1, (total - task.Received) / task.BytesPerSecond);
        var ts = TimeSpan.FromSeconds(seconds);
        if (ts.TotalHours >= 1)
            return $"{(int)ts.TotalHours} hr {ts.Minutes} min left";
        if (ts.TotalMinutes >= 1)
            return $"{(int)Math.Ceiling(ts.TotalMinutes)} min left";
        return $"{Math.Max(1, (int)Math.Ceiling(ts.TotalSeconds))} sec left";
    }

    private void RedrawSparkline()
    {
        var width = SparklineCanvas.Bounds.Width;
        var height = SparklineCanvas.Bounds.Height;
        if (width <= 8 || height <= 8)
            return;

        // Draw subtle grid lines
        var grid = new StreamGeometry();
        using (var ctx = grid.Open())
        {
            for (var i = 1; i <= 7; i++)
            {
                var x = width * (i / 8.0);
                ctx.BeginFigure(new Point(x, 10), false);
                ctx.LineTo(new Point(x, height - 10));
            }
            for (var i = 1; i <= 3; i++)
            {
                var y = height * (i / 4.0);
                ctx.BeginFigure(new Point(0, y), false);
                ctx.LineTo(new Point(width, y));
            }
        }
        SparklineGrid.Data = grid;

        if (samples.Count < 2)
        {
            SparklineHalo.Points = [];
            SparklineTrace.Points = [];
            SparklineDot.IsVisible = false;
            return;
        }

        var peak = Math.Max(1024, samples.Max() * 1.15);
        var points = new List<Point>(samples.Count);
        var stepX = width / Math.Max(1, samples.Count - 1);
        for (var i = 0; i < samples.Count; i++)
        {
            var x = i * stepX;
            var norm = Math.Clamp(samples[i] / peak, 0, 1);
            var y = height - 10 - norm * (height - 20);
            points.Add(new Point(x, y));
        }

        SparklineHalo.Points = points;
        SparklineTrace.Points = points;
        var tip = points[^1];
        Canvas.SetLeft(SparklineDot, Math.Clamp(tip.X - 5, 0, width - 10));
        Canvas.SetTop(SparklineDot, Math.Clamp(tip.Y - 5, 0, height - 10));
        SparklineDot.IsVisible = true;
    }

    private void OnSparklineSizeChanged(object? sender, SizeChangedEventArgs e) => RedrawSparkline();

    private void OnHeaderPointerPressed(object? sender, PointerPressedEventArgs e)
    {
        if (e.GetCurrentPoint(this).Properties.IsLeftButtonPressed)
            BeginMoveDrag(e);
    }

    private void OnOpenDownloadsClicked(object? sender, RoutedEventArgs e) =>
        OpenDownloadsRequested?.Invoke();

    private void OnToggleExpandedClicked(object? sender, RoutedEventArgs e)
    {
        expanded = !expanded;
        Width = expanded ? 470 : 354;
        ExpandIcon.Data = expanded ? CollapseGeometry : ExpandGeometry;
        ToolTip.SetTip(ExpandButton, expanded ? "Collapse speed graph" : "Expand speed graph");
        Refresh();
    }

    private void OnTogglePinClicked(object? sender, RoutedEventArgs e)
    {
        Topmost = !Topmost;
        PinIcon.Stroke = Topmost ? LavenderSoftBrush : TextPrimary;
        ToolTip.SetTip(PinButton, Topmost ? "Unpin from top" : "Pin on top");
    }

    private void OnHideClicked(object? sender, RoutedEventArgs e) => Hide();

    private async void OnPlayPauseClicked(object? sender, RoutedEventArgs e)
    {
        if (engine.Coordinator is null || currentTask is null)
            return;

        await ToggleTaskAsync(currentTask.Id,
            currentTask.State is DownloadState.Queued or DownloadState.Starting or DownloadState.Downloading or DownloadState.RetryWaiting or DownloadState.Assembling);
    }

    private void OnOpenFolderClicked(object? sender, RoutedEventArgs e)
    {
        if (currentTask is not null && !string.IsNullOrWhiteSpace(currentTask.Destination))
            engine.RevealInFolder(currentTask.Destination);
    }

    private void OnToggleQueueClicked(object? sender, RoutedEventArgs e)
    {
        queueExpanded = !queueExpanded;
        QueueList.IsVisible = queueExpanded;
        QueueChevron.Data = queueExpanded ? QueueUpGeometry : QueueDownGeometry;
    }

    private async void OnQueueRowActionClicked(object? sender, RoutedEventArgs e)
    {
        if ((sender as Control)?.DataContext is FloatingQueueRow row)
            await ToggleTaskAsync(row.Id, row.IsPausable);
    }

    private async Task ToggleTaskAsync(Guid id, bool isPausable)
    {
        if (engine.Coordinator is null)
            return;
        try
        {
            if (isPausable)
                await engine.Coordinator.PauseAsync(id);
            else
                engine.Coordinator.Resume(id);
            Refresh();
        }
        catch { /* Handled on next tick */ }
    }
}
