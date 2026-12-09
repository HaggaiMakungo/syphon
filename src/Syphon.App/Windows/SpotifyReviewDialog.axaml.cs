using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Media;
using Syphon.App.Services;
using Syphon.Engine;

namespace Syphon.App.Windows;

public sealed record ReviewQueueEntry(
    SpotifyReviewItem Item,
    string Title,
    string Artist,
    int? DurationMs,
    bool IsSelected,
    IBrush AccentBrush,
    double AccentOpacity,
    IBrush RowBackground)
{
    public IBrush RowBorder { get; } = IsSelected ? SolidColorBrush.Parse("#aa8f85f0") : Brushes.Transparent;

    public string Subtitle
    {
        get
        {
            if (DurationMs is not int ms || ms <= 0)
                return Artist;
            var ts = TimeSpan.FromMilliseconds(ms);
            return $"{Artist} · {ts:m\\:ss}";
        }
    }
}

public sealed record YoutubeCandidateRow(
    YoutubeTools.MusicSearchCandidate Candidate,
    string Title,
    string ChannelAndDuration,
    string DeltaText,
    IBrush DeltaBrush,
    bool HasDelta,
    double Closeness,
    string CloseTone,
    bool IsBest,
    string Detail);

public partial class SpotifyReviewDialog : DialogWindow
{
    private static readonly IBrush LavenderBrush = SolidColorBrush.Parse("#8f85f0");
    private static readonly IBrush MutedAccentBrush = SolidColorBrush.Parse("#6b6778");
    private static readonly IBrush SelectedBg = SolidColorBrush.Parse("#2d2850");
    private static readonly IBrush DefaultRowBg = SolidColorBrush.Parse("#29292d");
    private static readonly IBrush EmeraldBrush = SolidColorBrush.Parse("#6ee7b7");
    private static readonly IBrush AmberBrush = SolidColorBrush.Parse("#f5c469");
    private static readonly IBrush RoseBrush = SolidColorBrush.Parse("#ffb8c2");

    private readonly EngineHost engine;
    private readonly Guid collectionId;
    private readonly Dictionary<string, YoutubeTools.MusicSearchCandidate[]> searchCache = new(StringComparer.OrdinalIgnoreCase);
    private List<SpotifyReviewItem> items = [];
    private YoutubeTools.MusicSearchCandidate[]? shownCandidates;
    private SpotifyReviewItem? selectedItem;
    private MusicMatching.Album? loadedAlbum;
    private CancellationTokenSource? searchCts;
    private CancellationTokenSource? metadataCts;
    private bool busy;

    // Required for XAML runtime loader (AVLN3001).
    public SpotifyReviewDialog() : this(new EngineHost(), Guid.Empty) { }

    public SpotifyReviewDialog(EngineHost engine, Guid collectionId)
    {
        this.engine = engine;
        this.collectionId = collectionId;
        InitializeComponent();

        Closed += (_, _) =>
        {
            searchCts?.Cancel();
            searchCts?.Dispose();
            metadataCts?.Cancel();
            metadataCts?.Dispose();
        };

        ReloadItems(selectIndex: 0);
        _ = LoadAlbumMetadataAsync();
    }

    private async Task LoadAlbumMetadataAsync()
    {
        var snapshot = engine.GetSpotifyReviewSnapshot(collectionId);
        if (snapshot is null || string.IsNullOrWhiteSpace(snapshot.SourceUrl))
            return;

        metadataCts?.Cancel();
        metadataCts?.Dispose();
        var cts = new CancellationTokenSource();
        metadataCts = cts;
        try
        {
            var album = await MusicMatching.ReadAlbumAsync(snapshot.SourceUrl, cts.Token);
            if (cts.IsCancellationRequested)
                return;

            loadedAlbum = album;
            EnrichItemsFromAlbum(album);
            RenderQueue();
            UpdateSelectedHeader();
            if (selectedItem is not null && shownCandidates is { Length: > 0 })
                DisplayCandidates(shownCandidates, selectedItem);
        }
        catch { /* Fallback metadata from stored collection remains usable */ }
    }

    private void EnrichItemsFromAlbum(MusicMatching.Album album)
    {
        for (var i = 0; i < items.Count; i++)
        {
            var item = items[i];
            var match = album.Tracks.FirstOrDefault(t => string.Equals(t.Title, item.Title, StringComparison.OrdinalIgnoreCase));
            if (match is null)
                continue;

            var enriched = item with
            {
                Artist = string.IsNullOrWhiteSpace(match.Artist) ? item.Artist : match.Artist,
                DurationMs = item.DurationMs ?? match.DurationMs,
                SpotifyTrackUrl = item.SpotifyTrackUrl ?? match.Url
            };
            items[i] = enriched;
            if (selectedItem is not null && ReferenceKey(selectedItem) == ReferenceKey(item))
                selectedItem = enriched;
        }
    }

    private static string ReferenceKey(SpotifyReviewItem item) =>
        item.FailedTaskId?.ToString("N") ?? $"unmatched:{item.Title}";

    private void ReloadItems(int selectIndex)
    {
        var snapshot = engine.GetSpotifyReviewSnapshot(collectionId);
        if (snapshot is null || snapshot.Items.Count == 0)
        {
            items = [];
            selectedItem = null;
            RemainingBadgeText.Text = "0";
            TrackQueueList.ItemsSource = null;
            Close();
            return;
        }

        Title = $"Review tracks · {snapshot.Name}";
        items = snapshot.Items.ToList();
        if (loadedAlbum is not null)
            EnrichItemsFromAlbum(loadedAlbum);

        var clamped = Math.Clamp(selectIndex, 0, items.Count - 1);
        SelectItem(items[clamped]);
    }

    private void SelectItem(SpotifyReviewItem item)
    {
        selectedItem = item;
        RenderQueue();
        UpdateSelectedHeader();
        ManualUrlBox.Text = "";
        ErrorText.IsVisible = false;

        var defaultQuery = string.IsNullOrWhiteSpace(item.Artist)
            ? $"{item.Title} audio"
            : $"{item.Artist} {item.Title} audio";
        SearchQueryBox.Text = defaultQuery;
        _ = RunSearchAsync(defaultQuery, item);
    }

    private void RenderQueue()
    {
        RemainingBadgeText.Text = items.Count.ToString();
        var selectedKey = selectedItem is not null ? ReferenceKey(selectedItem) : "";
        TrackQueueList.ItemsSource = items.Select(item =>
        {
            var isSel = ReferenceKey(item) == selectedKey;
            return new ReviewQueueEntry(
                item,
                item.Title,
                item.Artist,
                item.DurationMs,
                isSel,
                isSel ? LavenderBrush : MutedAccentBrush,
                isSel ? 1.0 : 0.45,
                isSel ? SelectedBg : DefaultRowBg);
        }).ToArray();
    }

    private void UpdateSelectedHeader()
    {
        if (selectedItem is null)
            return;

        TrackTitleText.Text = selectedItem.Title.ToUpperInvariant();
        var parts = new List<string>();
        if (!string.IsNullOrWhiteSpace(selectedItem.Artist))
            parts.Add(selectedItem.Artist);
        if (selectedItem.DurationMs is int ms && ms > 0)
            parts.Add($"Target {TimeSpan.FromMilliseconds(ms):m\\:ss}");
        if (!string.IsNullOrWhiteSpace(selectedItem.FailureReason))
            parts.Add(selectedItem.FailureReason);
        TrackMetaText.Text = string.Join(" · ", parts);
        ToolTip.SetTip(TrackMetaText, TrackMetaText.Text);
    }

    private async Task RunSearchAsync(string query, SpotifyReviewItem forItem)
    {
        searchCts?.Cancel();
        searchCts?.Dispose();
        var cts = new CancellationTokenSource();
        searchCts = cts;

        var trimmed = query.Trim();
        if (trimmed.Length == 0)
        {
            CandidateList.ItemsSource = null;
            CandidateStatusText.Text = "Enter a search query or paste a YouTube URL below.";
            CandidateStatusText.IsVisible = true;
            return;
        }

        if (searchCache.TryGetValue(trimmed, out var cached))
        {
            DisplayCandidates(cached, forItem);
            return;
        }

        CandidateList.ItemsSource = null;
        CandidateStatusText.Text = "Searching YouTube candidates…";
        CandidateStatusText.IsVisible = true;
        SearchButton.IsEnabled = false;

        try
        {
            var results = await YoutubeTools.SearchMusicCandidatesAsync(trimmed, count: 6, cts.Token);
            if (cts.IsCancellationRequested)
                return;

            searchCache[trimmed] = results;
            if (selectedItem is not null && ReferenceKey(selectedItem) == ReferenceKey(forItem))
                DisplayCandidates(results, forItem);
        }
        catch (OperationCanceledException) { }
        catch (Exception ex)
        {
            if (!cts.IsCancellationRequested && selectedItem is not null && ReferenceKey(selectedItem) == ReferenceKey(forItem))
            {
                CandidateList.ItemsSource = null;
                CandidateStatusText.Text = ex.Message;
                CandidateStatusText.IsVisible = true;
            }
        }
        finally
        {
            if (ReferenceEquals(searchCts, cts))
                SearchButton.IsEnabled = true;
        }
    }

    private void DisplayCandidates(YoutubeTools.MusicSearchCandidate[] candidates, SpotifyReviewItem target)
    {
        // The album metadata (track length) can arrive after the search was started; prefer the enriched copy.
        if (selectedItem is not null && ReferenceKey(selectedItem) == ReferenceKey(target))
            target = selectedItem;
        shownCandidates = candidates;
        if (candidates.Length == 0)
        {
            CandidateList.ItemsSource = null;
            CandidateStatusText.Text = "No matching YouTube uploads found. Adjust the search query or paste a URL below.";
            CandidateStatusText.IsVisible = true;
            return;
        }

        CandidateStatusText.IsVisible = false;
        var targetSeconds = target.DurationMs is int ms && ms > 0 ? ms / 1000.0 : (double?)null;

        var bestCandidate = targetSeconds is double want
            ? candidates
                .Where(x => x.DurationSeconds is double d && Math.Abs(d - want) <= MusicMatching.DurationToleranceSeconds)
                .OrderBy(x => Math.Abs(x.DurationSeconds!.Value - want))
                .FirstOrDefault()
            : null;

        CandidateList.ItemsSource = candidates.Select(c =>
        {
            var durText = c.DurationSeconds is double sec
                ? TimeSpan.FromSeconds(Math.Max(0, sec)).ToString(sec >= 3600 ? @"h\:mm\:ss" : @"m\:ss")
                : "unknown duration";

            var deltaText = "";
            var deltaBrush = MutedAccentBrush;
            var hasDelta = false;
            var closeness = 0.5;
            var closeTone = "mid";
            var verdict = "";
            if (targetSeconds is double expected && c.DurationSeconds is double actual)
            {
                var diff = (int)Math.Round(actual - expected);
                var abs = Math.Abs(diff);
                deltaText = diff switch
                {
                    0 => "exact",
                    > 0 => $"+{diff}s",
                    < 0 => $"{diff}s"
                };
                deltaBrush = abs <= MusicMatching.DurationToleranceSeconds ? EmeraldBrush :
                             abs <= 20 ? AmberBrush : RoseBrush;
                hasDelta = true;
                closeness = Math.Clamp(1 - abs / 90.0, 0.06, 1);
                closeTone = abs <= MusicMatching.DurationToleranceSeconds ? "good" : abs <= 20 ? "mid" : "bad";
                verdict = diff == 0 || abs <= MusicMatching.DurationToleranceSeconds
                    ? (abs == 0 ? "same length" : $"{(diff > 0 ? "+" : "-")}{abs}s")
                    : diff > 0 ? $"+{abs}s longer" : $"{abs}s shorter";
            }

            return new YoutubeCandidateRow(
                c,
                c.Title,
                $"{c.Channel} · {durText}",
                deltaText,
                deltaBrush,
                hasDelta,
                closeness,
                closeTone,
                bestCandidate is not null && ReferenceEquals(bestCandidate, c),
                string.IsNullOrEmpty(verdict) ? $"{c.Channel} · {durText}" : $"{c.Channel} · {durText} · {verdict}");
        }).ToArray();
    }

    private void SetBusy(bool isBusy)
    {
        busy = isBusy;
        SearchButton.IsEnabled = !isBusy;
        VerifyUseButton.IsEnabled = !isBusy;
        SkipButton.IsEnabled = !isBusy;
    }

    private void ShowError(string message)
    {
        ErrorText.Text = message;
        ErrorText.IsVisible = true;
    }

    private async Task ApproveSelectedAsync(Uri youtubeUrl)
    {
        if (busy || selectedItem is null)
            return;

        ErrorText.IsVisible = false;
        SetBusy(true);
        try
        {
            var currentIndex = items.FindIndex(x => ReferenceKey(x) == ReferenceKey(selectedItem));
            await engine.ApproveSpotifyReviewCandidateAsync(collectionId, selectedItem, youtubeUrl, loadedAlbum);
            ReloadItems(selectIndex: Math.Max(0, currentIndex));
        }
        catch (Exception ex)
        {
            ShowError(ex.Message);
        }
        finally
        {
            SetBusy(false);
        }
    }

    private void OnQueueTrackClicked(object? sender, RoutedEventArgs e)
    {
        if (!busy && (sender as Control)?.DataContext is ReviewQueueEntry entry)
            SelectItem(entry.Item);
    }

    private void OnSearchClicked(object? sender, RoutedEventArgs e)
    {
        if (!busy && selectedItem is not null)
            _ = RunSearchAsync(SearchQueryBox.Text ?? "", selectedItem);
    }

    private void OnSearchBoxKeyDown(object? sender, KeyEventArgs e)
    {
        if (e.Key == Key.Enter && !busy && selectedItem is not null)
        {
            e.Handled = true;
            _ = RunSearchAsync(SearchQueryBox.Text ?? "", selectedItem);
        }
    }

    private async void OnUseCandidateClicked(object? sender, RoutedEventArgs e)
    {
        if ((sender as Control)?.DataContext is YoutubeCandidateRow row)
            await ApproveSelectedAsync(row.Candidate.Url);
    }

    private async void OnVerifyManualClicked(object? sender, RoutedEventArgs e) =>
        await VerifyAndUseManualUrlAsync();

    private async void OnManualUrlKeyDown(object? sender, KeyEventArgs e)
    {
        if (e.Key == Key.Enter)
        {
            e.Handled = true;
            await VerifyAndUseManualUrlAsync();
        }
    }

    private async Task VerifyAndUseManualUrlAsync()
    {
        if (busy || selectedItem is null)
            return;

        var raw = ManualUrlBox.Text?.Trim() ?? "";
        if (!Uri.TryCreate(raw, UriKind.Absolute, out var url) || !YoutubeTools.IsYoutubeVideoTarget(url))
        {
            ShowError("Paste an individual YouTube watch link first.");
            return;
        }

        await ApproveSelectedAsync(url);
    }

    private async void OnSkipTrackClicked(object? sender, RoutedEventArgs e)
    {
        if (busy || selectedItem is null)
            return;

        ErrorText.IsVisible = false;
        SetBusy(true);
        try
        {
            var currentIndex = items.FindIndex(x => ReferenceKey(x) == ReferenceKey(selectedItem));
            await engine.SkipSpotifyReviewItemAsync(collectionId, selectedItem);
            ReloadItems(selectIndex: Math.Max(0, currentIndex));
        }
        catch (Exception ex)
        {
            ShowError(ex.Message);
        }
        finally
        {
            SetBusy(false);
        }
    }

    private void OnDoneClicked(object? sender, RoutedEventArgs e) => Close();
}
