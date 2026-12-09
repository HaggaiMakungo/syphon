using System.ComponentModel;
using Avalonia.Controls;
using Avalonia.Interactivity;
using Avalonia.Platform.Storage;
using Syphon.App.Services;
using Syphon.App.ViewModels;
using Syphon.BrowserBridge;
using Syphon.Core;
using Syphon.Engine;

namespace Syphon.App.Windows;

public partial class AddDownloadDialog : DialogWindow
{
    private sealed record FormatOption(string Id, string Label)
    {
        public override string ToString() => Label;
    }

    private sealed record QualityOption(string? YoutubeFormat, string Label)
    {
        public override string ToString() => Label;
    }

    public sealed class CollectionItemOption : INotifyPropertyChanged
    {
        private bool isSelected;

        public event PropertyChangedEventHandler? PropertyChanged;

        public int Position { get; }
        public string DisplayLabel { get; }
        public bool IsAvailable { get; }
        public YoutubeTools.PlaylistVideo? PlaylistVideo { get; }
        public MusicMatching.AlbumTrack? SpotifyTrack { get; }

        public bool IsSelected
        {
            get => isSelected;
            set
            {
                if (isSelected != value)
                {
                    isSelected = value;
                    PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(IsSelected)));
                }
            }
        }

        public CollectionItemOption(YoutubeTools.PlaylistVideo video)
        {
            Position = video.Position;
            PlaylistVideo = video;
            IsAvailable = video.VideoId is not null;
            isSelected = IsAvailable;
            var dur = video.Duration is double secs ? FormatDuration(secs) : "";
            var avail = IsAvailable ? "" : " (unavailable)";
            DisplayLabel = $"{video.Position}. {video.Title}{dur}{avail}";
        }

        public CollectionItemOption(int index, MusicMatching.AlbumTrack track)
        {
            Position = index;
            SpotifyTrack = track;
            IsAvailable = true;
            isSelected = true;
            DisplayLabel = $"{index}. {track.Artist} - {track.Title}{FormatDuration(track.DurationMs / 1000d)}";
        }
    }

    private static readonly FormatOption[] PlaylistFormats =
    [
        new("best", "Best MP4 Video"),
        new("1080", "Up to 1080p MP4"),
        new("mp3", "MP3 Audio")
    ];

    private static readonly FormatOption[] SpotifyFormats =
    [
        new("mp3", "MP3 Audio"),
        new("m4a", "M4A Audio"),
        new("opus", "OPUS Audio"),
        new("flac", "FLAC Audio"),
        new("wav", "WAV Audio")
    ];

    private static readonly FormatOption[] MediaFormats =
    [
        new("mp4", "MP4 Video"),
        new("mp3", "MP3 Audio"),
        new("m4a", "M4A Audio"),
        new("opus", "OPUS Audio"),
        new("flac", "FLAC Audio"),
        new("wav", "WAV Audio")
    ];

    private readonly EngineHost engine;
    private bool filenameEditedByUser;
    private bool submitting;
    private CancellationTokenSource? inspectCts;
    private CancellationTokenSource? submitCts;
    private MediaInfo? inspectedInfo;
    private string? inspectedUrl;
    private Guid? inspectionId;
    private YoutubeTools.Playlist? loadedPlaylist;
    private MusicMatching.Album? loadedAlbum;
    private string? loadedCollectionUrl;
    private List<CollectionItemOption> collectionOptions = [];

    public BrowserRequest? BrowserRequest { get; private set; }
    public BrowserAcceptance? BrowserAcceptance { get; private set; }
    public bool Accepted { get; private set; }

    // Required for XAML runtime loader (AVLN3001); runtime callers use AddDownloadDialog(EngineHost).
    public AddDownloadDialog() : this(new EngineHost(), null) { }

    public AddDownloadDialog(EngineHost engine, string? initialUrl = null)
    {
        this.engine = engine;
        InitializeComponent();
        FolderBox.Text = engine.EffectiveDownloadFolder;
        SingleConnectionCheck.IsChecked = engine.Preferences.PreferSingleConnection;

        FormatBox.ItemsSource = MediaFormats;
        FormatBox.SelectedIndex = 0;
        ResetQualities();
        FilenameContainer.IsVisible = false;
        AdvancedExpander.IsVisible = false;
        DownloadNowButton.IsEnabled = false;
        AddPausedButton.IsEnabled = false;
        if (!string.IsNullOrWhiteSpace(initialUrl))
            UrlBox.Text = initialUrl;

        FilenameBox.TextChanged += (_, _) =>
        {
            if (FilenameBox.IsFocused)
                filenameEditedByUser = !string.IsNullOrWhiteSpace(FilenameBox.Text);
        };

        Opened += (_, _) => UrlBox.Focus();
        Closed += (_, _) =>
        {
            CancelInspection();
            submitCts?.Cancel();
            submitCts?.Dispose();
            submitCts = null;
        };
    }

    public void PrefillFromBrowser(BrowserRequest request)
    {
        BrowserRequest = request;
        UrlBox.Text = request.Url ?? "";
        UrlBox.IsReadOnly = true;

        if (!string.IsNullOrWhiteSpace(request.Format))
        {
            var match = MediaFormats.FirstOrDefault(f => string.Equals(f.Id, request.Format, StringComparison.OrdinalIgnoreCase));
            if (match is not null)
                FormatBox.SelectedItem = match;
        }

        if (!string.IsNullOrWhiteSpace(request.YoutubeFormat))
        {
            var label = string.IsNullOrWhiteSpace(request.Quality)
                ? request.YoutubeFormat
                : request.Quality;
            QualityBox.ItemsSource = new[]
            {
                new QualityOption(null, "Best available"),
                new QualityOption(request.YoutubeFormat, label)
            };
            QualityBox.SelectedIndex = 1;
        }

        if (!string.IsNullOrWhiteSpace(request.Title))
            FilenameBox.Watermark = request.Title;

        if (!string.IsNullOrWhiteSpace(request.SuggestedFilename) &&
            !(Uri.TryCreate(request.Url, UriKind.Absolute, out var url) && PageVideoTools.IsKnownVideoPage(url)))
        {
            var normalized = DownloadCoordinator.NormalizeSuggestedFilename(request.SuggestedFilename) ?? request.SuggestedFilename;
            FilenameBox.Text = normalized;
            filenameEditedByUser = true;
        }
    }

    private void ResetQualities()
    {
        QualityBox.ItemsSource = new[] { new QualityOption(null, "Best available") };
        QualityBox.SelectedIndex = 0;
    }

    private void CancelInspection()
    {
        inspectCts?.Cancel();
        inspectCts?.Dispose();
        inspectCts = null;
        InspectButton.IsEnabled = true;
        InspectButton.Content = "Inspect qualities";
    }

    private void OnAdvancedToggleClicked(object? sender, RoutedEventArgs e)
    {
        AdvancedBody.IsVisible = !AdvancedBody.IsVisible;
        AdvancedChevron.RenderTransform = AdvancedBody.IsVisible ? new Avalonia.Media.RotateTransform(180) : null;
    }

    private void OnSampleLinkClicked(object? sender, RoutedEventArgs e) =>
        UrlBox.Text = "https://proof.ovh.net/files/1Mb.dat";

    private void OnUrlTextChanged(object? sender, TextChangedEventArgs e)
    {
        var raw = UrlBox.Text?.Trim() ?? "";
        var validUri = Uri.TryCreate(raw, UriKind.Absolute, out var uri) && uri.Scheme is ("http" or "https");
        var isYoutubePlaylist = validUri && EngineHost.IsYoutubePlaylistUrl(uri!);
        var isSpotifyTrack = validUri && EngineHost.IsSpotifyTrackUrl(uri!);
        var isSpotifyCollection = validUri && EngineHost.IsSpotifyCollectionUrl(uri!);
        var isCollectionMode = isYoutubePlaylist || isSpotifyTrack || isSpotifyCollection;
        var isVideoPage = validUri && !isCollectionMode && (PageVideoTools.IsKnownVideoPage(uri!) || BrowserRequest?.Format is not null);

        CollectionPanel.IsVisible = isCollectionMode;
        MediaOptionsPanel.IsVisible = isVideoPage;
        AdvancedExpander.IsVisible = validUri && !isVideoPage && !isCollectionMode;
        FilenameContainer.IsVisible = validUri && !isCollectionMode;
        // The rest of the form unfolds once there is a link to work with.
        FolderContainer.IsVisible = validUri;
        SampleHint.IsVisible = !validUri;
        DownloadNowButton.IsEnabled = validUri;
        AddPausedButton.IsEnabled = validUri;

        if (!string.Equals(loadedCollectionUrl, raw, StringComparison.Ordinal))
        {
            loadedPlaylist = null;
            loadedAlbum = null;
            loadedCollectionUrl = null;
            collectionOptions = [];
            CollectionItemsControl.ItemsSource = null;
            CollectionListScroll.IsVisible = false;
            SelectionButtonsPanel.IsVisible = false;

            if (isYoutubePlaylist)
            {
                CollectionHeadingText.Text = "YouTube playlist detected";
                CollectionStatusText.Text = "Load playlist items to choose specific videos, or click Download now.";
                CollectionFormatBox.ItemsSource = PlaylistFormats;
                CollectionFormatBox.SelectedIndex = 0;
            }
            else if (isSpotifyCollection)
            {
                CollectionHeadingText.Text = "Spotify collection detected";
                CollectionStatusText.Text = "Load tracks to select songs, then choose audio format.";
                CollectionFormatBox.ItemsSource = SpotifyFormats;
                CollectionFormatBox.SelectedIndex = 0;
            }
            else if (isSpotifyTrack)
            {
                CollectionHeadingText.Text = "Spotify track detected";
                CollectionStatusText.Text = "Syphon will match this track to an audio stream automatically.";
                CollectionFormatBox.ItemsSource = SpotifyFormats;
                CollectionFormatBox.SelectedIndex = 0;
            }
        }

        if (!string.Equals(inspectedUrl, raw, StringComparison.Ordinal))
        {
            CancelInspection();
            inspectedInfo = null;
            inspectedUrl = null;
            inspectionId = null;
            ResetQualities();
            FilenameBox.Watermark = "Auto-detected from URL or video title";
            MediaStatusText.Text = "Choose MP4 or audio extraction, or inspect available qualities.";
        }

        if (filenameEditedByUser || !validUri || isCollectionMode)
            return;

        if (isVideoPage)
        {
            FilenameBox.Text = "";
            return;
        }

        var candidate = Path.GetFileName(Uri.UnescapeDataString(uri!.AbsolutePath));
        if (!string.IsNullOrWhiteSpace(candidate))
            FilenameBox.Text = candidate;
    }

    private void OnFormatSelectionChanged(object? sender, SelectionChangedEventArgs e)
    {
        var selected = FormatBox.SelectedItem as FormatOption;
        QualityContainer.IsVisible = selected?.Id == "mp4";
    }

    private async void OnInspectClicked(object? sender, RoutedEventArgs e)
    {
        ErrorText.IsVisible = false;
        var rawUrl = UrlBox.Text?.Trim() ?? "";
        if (!Uri.TryCreate(rawUrl, UriKind.Absolute, out var uri) || !PageVideoTools.IsKnownVideoPage(uri))
        {
            ShowError("Enter a supported video page link first.");
            return;
        }

        CancelInspection();
        var cts = new CancellationTokenSource();
        inspectCts = cts;
        InspectButton.IsEnabled = false;
        InspectButton.Content = "Inspecting…";
        MediaStatusText.Text = "Fetching video streams and formats…";

        try
        {
            var info = await YoutubeTools.InspectAsync(uri, cts.Token);
            if (cts.IsCancellationRequested)
                return;

            inspectedInfo = info;
            inspectedUrl = rawUrl;
            inspectionId = engine.RememberInspection(PageVideoTools.CanonicalUrl(uri), info);

            var options = new List<QualityOption> { new(null, "Best available") };
            foreach (var choice in info.Qualities)
            {
                var tier = choice.QualityHeight is int qh ? $"{qh}p" : $"{choice.Height}p";
                var codec = string.IsNullOrWhiteSpace(choice.Codec) ? "" : $" · {choice.Codec}";
                var size = choice.EstimatedBytes is long bytes ? $" · ~{DownloadItemViewModel.FormatBytes(bytes)}" : "";
                options.Add(new QualityOption(choice.YoutubeFormat, $"{tier}{codec}{size}"));
            }
            QualityBox.ItemsSource = options;
            QualityBox.SelectedIndex = 0;

            var durationText = info.Duration is double secs ? FormatDuration(secs) : "";
            MediaStatusText.Text = string.IsNullOrWhiteSpace(info.Title)
                ? $"Detected {info.Qualities.Length} video qualities{durationText}."
                : $"{info.Title}{durationText}";

            if (!filenameEditedByUser && !string.IsNullOrWhiteSpace(info.Title))
                FilenameBox.Watermark = info.Title;
        }
        catch (OperationCanceledException) { }
        catch (Exception ex)
        {
            MediaStatusText.Text = ex.Message;
        }
        finally
        {
            if (ReferenceEquals(inspectCts, cts))
            {
                inspectCts.Dispose();
                inspectCts = null;
                InspectButton.IsEnabled = true;
                InspectButton.Content = "Inspect qualities";
            }
        }
    }

    private static string FormatDuration(double seconds)
    {
        var ts = TimeSpan.FromSeconds(Math.Max(0, seconds));
        return ts.TotalHours >= 1 ? $" ({ts:h\\:mm\\:ss})" : $" ({ts:m\\:ss})";
    }

    private void OnSelectAllClicked(object? sender, RoutedEventArgs e)
    {
        foreach (var item in collectionOptions)
        {
            if (item.IsAvailable)
                item.IsSelected = true;
        }
    }

    private void OnSelectNoneClicked(object? sender, RoutedEventArgs e)
    {
        foreach (var item in collectionOptions)
            item.IsSelected = false;
    }

    private async void OnLoadCollectionClicked(object? sender, RoutedEventArgs e)
    {
        ErrorText.IsVisible = false;
        var rawUrl = UrlBox.Text?.Trim() ?? "";
        if (!Uri.TryCreate(rawUrl, UriKind.Absolute, out var uri))
        {
            ShowError("Enter a valid link first.");
            return;
        }

        CancelInspection();
        var cts = new CancellationTokenSource();
        inspectCts = cts;
        LoadCollectionButton.IsEnabled = false;
        LoadCollectionButton.Content = "Loading…";

        try
        {
            await LoadCollectionAsync(uri, rawUrl, cts.Token);
        }
        catch (OperationCanceledException) { }
        catch (Exception ex)
        {
            CollectionStatusText.Text = ex.Message;
        }
        finally
        {
            if (ReferenceEquals(inspectCts, cts))
            {
                inspectCts.Dispose();
                inspectCts = null;
                LoadCollectionButton.IsEnabled = true;
                LoadCollectionButton.Content = "Load items";
            }
        }
    }

    private async Task LoadCollectionAsync(Uri uri, string rawUrl, CancellationToken ct)
    {
        if (EngineHost.IsYoutubePlaylistUrl(uri))
        {
            CollectionStatusText.Text = "Inspecting YouTube playlist…";
            var playlist = await YoutubeTools.InspectPlaylistAsync(uri, ct);
            loadedPlaylist = playlist;
            loadedAlbum = null;
            loadedCollectionUrl = rawUrl;
            collectionOptions = playlist.Videos.Select(v => new CollectionItemOption(v)).ToList();
            CollectionItemsControl.ItemsSource = collectionOptions;
            CollectionListScroll.IsVisible = collectionOptions.Count > 0;
            SelectionButtonsPanel.IsVisible = collectionOptions.Count > 0;
            var availableCount = collectionOptions.Count(c => c.IsAvailable);
            CollectionStatusText.Text = $"{playlist.Title} · {availableCount} available videos";
            return;
        }

        if (EngineHost.IsSpotifyCollectionUrl(uri))
        {
            CollectionStatusText.Text = "Reading Spotify track list…";
            var album = await MusicMatching.ReadAlbumAsync(rawUrl, ct);
            loadedAlbum = album;
            loadedPlaylist = null;
            loadedCollectionUrl = rawUrl;
            collectionOptions = album.Tracks.Select((t, i) => new CollectionItemOption(i + 1, t)).ToList();
            CollectionItemsControl.ItemsSource = collectionOptions;
            CollectionListScroll.IsVisible = collectionOptions.Count > 0;
            SelectionButtonsPanel.IsVisible = collectionOptions.Count > 0;
            CollectionStatusText.Text = $"{album.Title} · {album.Tracks.Length} tracks";
            return;
        }

        if (EngineHost.IsSpotifyTrackUrl(uri))
        {
            CollectionStatusText.Text = "Reading Spotify track info…";
            var track = await MusicMatching.ReadTrackAsync(rawUrl, ct);
            loadedPlaylist = null;
            loadedAlbum = null;
            loadedCollectionUrl = rawUrl;
            CollectionListScroll.IsVisible = false;
            SelectionButtonsPanel.IsVisible = false;
            CollectionStatusText.Text = $"{track.Artist} - {track.Title}{FormatDuration(track.DurationMs / 1000d)}";
        }
    }

    private async void OnBrowseClicked(object? sender, RoutedEventArgs e)
    {
        var folders = await StorageProvider.OpenFolderPickerAsync(new FolderPickerOpenOptions
        {
            Title = "Choose download folder",
            AllowMultiple = false
        });

        var chosen = folders.FirstOrDefault()?.TryGetLocalPath();
        if (!string.IsNullOrWhiteSpace(chosen))
            FolderBox.Text = chosen;
    }

    private void OnCancelClicked(object? sender, RoutedEventArgs e) => Close(false);

    private async void OnAddPausedClicked(object? sender, RoutedEventArgs e) => await SubmitAsync(startImmediately: false);

    private async void OnDownloadNowClicked(object? sender, RoutedEventArgs e) => await SubmitAsync(startImmediately: true);

    private async Task SubmitAsync(bool startImmediately)
    {
        if (submitting)
            return;

        submitting = true;
        DownloadNowButton.IsEnabled = false;
        AddPausedButton.IsEnabled = false;
        LoadCollectionButton.IsEnabled = false;
        submitCts?.Cancel();
        submitCts?.Dispose();
        submitCts = new CancellationTokenSource();
        var ct = submitCts.Token;

        try
        {
            ErrorText.IsVisible = false;
            ErrorText.Text = "";

            var rawUrl = UrlBox.Text?.Trim() ?? "";
            if (!Uri.TryCreate(rawUrl, UriKind.Absolute, out var uri) || uri.Scheme is not ("http" or "https"))
            {
                ShowError("Enter a valid HTTP or HTTPS download link.");
                return;
            }

            var folder = FolderBox.Text?.Trim() ?? "";
            if (string.IsNullOrWhiteSpace(folder))
            {
                ShowError("Choose a destination folder.");
                return;
            }

            if (EngineHost.IsYoutubePlaylistUrl(uri))
            {
                if (loadedPlaylist is null || !string.Equals(loadedCollectionUrl, rawUrl, StringComparison.Ordinal))
                    await LoadCollectionAsync(uri, rawUrl, ct);

                var selected = collectionOptions
                    .Where(o => o.IsSelected && o.PlaylistVideo is not null)
                    .Select(o => o.PlaylistVideo!)
                    .ToArray();
                var format = (CollectionFormatBox.SelectedItem as FormatOption)?.Id ?? "best";
                engine.QueueYoutubePlaylist(loadedPlaylist!, selected, folder, format, startImmediately);
                Accepted = true;
                Close(true);
                return;
            }

            if (EngineHost.IsSpotifyTrackUrl(uri))
            {
                CollectionStatusText.Text = "Matching Spotify track…";
                var format = (CollectionFormatBox.SelectedItem as FormatOption)?.Id ?? "mp3";
                var match = await MusicMatching.FindAsync(rawUrl, ct);
                if (match is null)
                {
                    ShowError($"No reliable audio match found within {MusicMatching.DurationToleranceSeconds} seconds.");
                    return;
                }
                engine.QueueSpotifyTrack(match, folder, format, startImmediately);
                Accepted = true;
                Close(true);
                return;
            }

            if (EngineHost.IsSpotifyCollectionUrl(uri))
            {
                if (loadedAlbum is null || !string.Equals(loadedCollectionUrl, rawUrl, StringComparison.Ordinal))
                    await LoadCollectionAsync(uri, rawUrl, ct);

                var album = loadedAlbum!;
                var selectedTracks = collectionOptions
                    .Where(o => o.IsSelected && o.SpotifyTrack is not null)
                    .Select(o => o.SpotifyTrack!)
                    .ToArray();
                if (selectedTracks.Length == 0)
                {
                    ShowError("Select at least one track to download.");
                    return;
                }

                var format = (CollectionFormatBox.SelectedItem as FormatOption)?.Id ?? "mp3";
                var matches = new List<MusicMatch>();
                var unmatched = new List<string>();
                for (var i = 0; i < selectedTracks.Length; i++)
                {
                    var track = selectedTracks[i];
                    CollectionStatusText.Text = $"Matching {i + 1} of {selectedTracks.Length}: {track.Title}…";
                    try
                    {
                        var match = await MusicMatching.FindAlbumTrackAsync(album, track.Url, ct);
                        if (match is not null)
                            matches.Add(match);
                        else
                            unmatched.Add(track.Title);
                    }
                    catch (IOException)
                    {
                        unmatched.Add(track.Title);
                    }
                }

                engine.QueueSpotifyCollection(album, matches, unmatched.ToArray(), rawUrl, folder, format, startImmediately);
                Accepted = true;
                Close(true);
                return;
            }

            var rawName = FilenameBox.Text?.Trim();
            if (!string.IsNullOrWhiteSpace(rawName) &&
                (Path.GetFileName(rawName) != rawName || rawName.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0))
            {
                ShowError("Enter a filename without folder separators or invalid characters.");
                return;
            }

            var isVideo = PageVideoTools.IsKnownVideoPage(uri) || BrowserRequest?.Format is not null;
            if (isVideo)
            {
                var format = (FormatBox.SelectedItem as FormatOption)?.Id ?? BrowserRequest?.Format ?? "mp4";
                var quality = format == "mp4"
                    ? (QualityBox.SelectedItem as QualityOption)?.YoutubeFormat ?? BrowserRequest?.YoutubeFormat
                    : null;
                var explicitName = string.IsNullOrWhiteSpace(rawName) || !filenameEditedByUser
                    ? null
                    : Path.ChangeExtension(rawName, "." + format);

                if (BrowserRequest is { } br)
                {
                    var coordinator = engine.Coordinator ?? throw new InvalidOperationException(engine.StartupError ?? "Download engine is not ready yet.");
                    var accepted = coordinator.AcceptBrowserDownload(
                        br.RequestId,
                        uri,
                        folder,
                        mediaFormat: format,
                        videoStream: br.VideoStream,
                        audioStream: br.AudioStream,
                        youtubeFormat: quality,
                        title: inspectedInfo?.Title ?? br.Title,
                        filename: explicitName,
                        startImmediately: startImmediately,
                        singleConnection: SingleConnectionCheck.IsChecked ?? engine.Preferences.PreferSingleConnection,
                        context: br.Context,
                        qualityHeight: br.QualityHeight,
                        inspectionId: inspectionId ?? br.InspectionId);
                    coordinator.SetSourcePage(accepted.TaskId, br.SourcePage);
                    BrowserAcceptance = accepted;
                }
                else
                {
                    engine.AddMediaDownload(
                        uri,
                        folder,
                        format,
                        quality,
                        inspectedInfo?.Title,
                        explicitName,
                        startImmediately,
                        inspectionId);
                }

                Accepted = true;
                Close(true);
                return;
            }

            string? expectedSha256 = null;
            if (!string.IsNullOrWhiteSpace(ExpectedSha256Box.Text))
            {
                var trimmed = ExpectedSha256Box.Text.Trim();
                if (trimmed.Length != 64 || !trimmed.All(Uri.IsHexDigit))
                {
                    ShowError("Enter a 64-character SHA-256 hex checksum.");
                    return;
                }
                expectedSha256 = trimmed.ToLowerInvariant();
            }

            var resolveFromResponse = string.IsNullOrWhiteSpace(rawName);
            string name;
            if (resolveFromResponse)
            {
                name = Path.GetFileName(Uri.UnescapeDataString(uri.AbsolutePath));
                if (string.IsNullOrWhiteSpace(name))
                    name = "download.bin";
            }
            else
            {
                name = rawName!;
            }

            var singleConn = SingleConnectionCheck.IsChecked ?? engine.Preferences.PreferSingleConnection;
            var destination = Path.Combine(folder, name);
            var duplicate = engine.FindDuplicate(uri, destination);

            if (duplicate is not null)
            {
                var resolution = await ResolveDuplicateAsync(duplicate, destination);
                if (resolution == DuplicateResolution.Cancel)
                    return;

                if (resolution == DuplicateResolution.UseExisting)
                {
                    var coordinator = engine.Coordinator ?? throw new InvalidOperationException(engine.StartupError ?? "Download engine is not ready yet.");
                    if (duplicate.ExistingTask is { } existing)
                    {
                        if (BrowserRequest is { } br)
                        {
                            BrowserAcceptance = coordinator.UseExistingBrowserDownload(
                                br.RequestId, existing.Id, uri, br.Format, br.VideoStream, br.AudioStream, br.YoutubeFormat, br.QualityHeight, br.Context);
                        }
                        if (startImmediately && existing.State is DownloadState.Paused or DownloadState.Failed)
                            coordinator.Resume(existing.Id);
                    }
                    Accepted = true;
                    Close(true);
                    return;
                }

                if (resolution == DuplicateResolution.ReplaceExisting)
                {
                    if (BrowserRequest is { } br)
                    {
                        var coordinator = engine.Coordinator ?? throw new InvalidOperationException(engine.StartupError ?? "Download engine is not ready yet.");
                        var targetDir = Path.GetDirectoryName(duplicate.Destination) ?? folder;
                        var stagedName = Path.GetFileName(engine.NextNumberedDestination(duplicate.Destination, alwaysNumber: true, maxFilenameLength: 120));
                        var accepted = coordinator.AcceptBrowserDownload(
                            br.RequestId,
                            uri,
                            targetDir,
                            filename: DownloadCoordinator.NormalizeSuggestedFilename(stagedName),
                            startImmediately: false,
                            singleConnection: singleConn,
                            context: br.Context,
                            resolveFilenameFromResponse: false);
                        if (expectedSha256 is not null)
                            coordinator.SetExpectedSha256(accepted.TaskId, expectedSha256);
                        coordinator.SetSourcePage(accepted.TaskId, br.SourcePage);
                        coordinator.ConfigureDuplicateReplacement(accepted.TaskId, duplicate.Destination, duplicate.ExistingTask?.Id);
                        if (startImmediately)
                            coordinator.Resume(accepted.TaskId);
                        BrowserAcceptance = accepted with { Task = coordinator.Get(accepted.TaskId) };
                    }
                    else
                    {
                        engine.AddDownloadWithReplacement(
                            uri,
                            duplicate.Destination,
                            duplicate.ExistingTask?.Id,
                            startImmediately,
                            resolveFilenameFromResponse: false,
                            singleConn,
                            expectedSha256);
                    }

                    Accepted = true;
                    Close(true);
                    return;
                }

                // SaveNumbered
                destination = engine.NextNumberedDestination(destination, alwaysNumber: true);
                resolveFromResponse = false;
            }

            if (BrowserRequest is { } browserReq)
            {
                var coordinator = engine.Coordinator ?? throw new InvalidOperationException(engine.StartupError ?? "Download engine is not ready yet.");
                var browserFilename = resolveFromResponse
                    ? null
                    : DownloadCoordinator.NormalizeSuggestedFilename(Path.GetFileName(destination));
                var accepted = coordinator.AcceptBrowserDownload(
                    browserReq.RequestId,
                    uri,
                    folder,
                    filename: browserFilename,
                    startImmediately: startImmediately,
                    singleConnection: singleConn,
                    context: browserReq.Context,
                    resolveFilenameFromResponse: browserFilename is null);
                if (expectedSha256 is not null)
                    coordinator.SetExpectedSha256(accepted.TaskId, expectedSha256);
                coordinator.SetSourcePage(accepted.TaskId, browserReq.SourcePage);
                BrowserAcceptance = accepted;
            }
            else
            {
                engine.AddDownload(
                    uri,
                    destination,
                    startImmediately,
                    resolveFromResponse,
                    singleConn,
                    expectedSha256);
            }

            Accepted = true;
            Close(true);
        }
        catch (OperationCanceledException) { }
        catch (Exception ex)
        {
            ShowError(ex.Message);
        }
        finally
        {
            DownloadNowButton.IsEnabled = true;
            AddPausedButton.IsEnabled = true;
            LoadCollectionButton.IsEnabled = true;
            submitting = false;
        }
    }

    private async Task<DuplicateResolution> ResolveDuplicateAsync(DuplicateMatch duplicate, string requestedDestination)
    {
        var pref = engine.Preferences.DuplicateAction;
        if (pref == "existing" && (duplicate.ExistingTask is not null || duplicate.FileExistsOnDisk))
            return DuplicateResolution.UseExisting;
        if (pref == "numbered")
            return DuplicateResolution.SaveNumbered;
        if (pref == "replace" && duplicate.CanReplace)
            return DuplicateResolution.ReplaceExisting;

        var numberedPreview = Path.GetFileName(engine.NextNumberedDestination(requestedDestination, alwaysNumber: true));
        var prompt = new DuplicateDownloadDialog(duplicate, numberedPreview);
        await prompt.ShowDialog(this);
        var resolution = prompt.Resolution;

        if (prompt.RememberChoice && resolution is DuplicateResolution.UseExisting or DuplicateResolution.SaveNumbered or DuplicateResolution.ReplaceExisting)
        {
            var savedPref = resolution switch
            {
                DuplicateResolution.UseExisting => "existing",
                DuplicateResolution.SaveNumbered => "numbered",
                DuplicateResolution.ReplaceExisting => "replace",
                _ => ""
            };
            engine.ApplyPreferences(engine.Preferences with { DuplicateAction = savedPref });
        }

        return resolution;
    }

    private void ShowError(string message)
    {
        ErrorText.Text = message;
        ErrorText.IsVisible = true;
    }
}
