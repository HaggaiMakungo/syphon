using System.Diagnostics;
using System.Text.RegularExpressions;
using Syphon.Core;
using Syphon.Engine;

namespace Syphon.App.Services;

public sealed record DuplicateMatch(
    string Destination,
    StoredDownload? ExistingTask,
    bool FileExistsOnDisk,
    bool CanReplace);

public sealed record SpotifyReviewItem(
    Guid? FailedTaskId,
    string Title,
    string Artist,
    int? DurationMs,
    string? SpotifyTrackUrl,
    string? FailureReason,
    bool IsUnmatched);

public sealed record SpotifyCollectionReviewSnapshot(
    Guid CollectionId,
    string Name,
    string? SourceUrl,
    IReadOnlyList<SpotifyReviewItem> Items);

/// <summary>Owns the in-process Syphon download coordinator, preferences, and desktop shell file helpers.</summary>
public sealed class EngineHost : IAsyncDisposable
{
    private readonly string preferencesPath;

    public string DataDirectory { get; }
    public string DefaultDownloadFolder { get; }
    public AppPreferences Preferences { get; private set; }
    public DownloadCoordinator? Coordinator { get; private set; }
    public bool IsInitializing { get; private set; } = true;
    public string? StartupError { get; private set; }

    public event Action? PreferencesChanged;

    public string EffectiveDownloadFolder =>
        !string.IsNullOrWhiteSpace(Preferences.SaveFolder)
            ? Preferences.SaveFolder!
            : DefaultDownloadFolder;

    public EngineHost()
    {
        var configuredDir = Environment.GetEnvironmentVariable("SYPHON_DATA_DIR");
        DataDirectory = !string.IsNullOrWhiteSpace(configuredDir)
            ? Path.GetFullPath(configuredDir)
            : Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), ".syphon-arachne");

        var userDownloads = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), "Downloads");
        DefaultDownloadFolder = Directory.Exists(userDownloads)
            ? userDownloads
            : Environment.GetFolderPath(Environment.SpecialFolder.MyDocuments);

        preferencesPath = Path.Combine(DataDirectory, "avalonia-prefs.json");
        Preferences = AppPreferences.Load(preferencesPath);
    }

    public async Task InitializeAsync()
    {
        if (Coordinator is not null)
            return;

        try
        {
            StartupError = null;
            Directory.CreateDirectory(DataDirectory);
            Coordinator = await DownloadCoordinator.OpenAsync(DataDirectory, BuildTransferOptions(Preferences));
        }
        catch (Exception ex)
        {
            StartupError = ex.Message;
        }
        finally
        {
            IsInitializing = false;
        }
    }

    public TransferOptions BuildTransferOptions(AppPreferences prefs)
    {
        var clean = prefs.Sanitized();
        return new TransferOptions
        {
            MaximumConnectionsPerFile = clean.MaximumConnectionsPerFile,
            MaximumConnectionsPerOrigin = Math.Max(4, clean.MaximumConnectionsPerFile),
            MaximumConcurrentDownloads = clean.MaximumConcurrentDownloads,
            GlobalBytesPerSecond = clean.GlobalSpeedLimitKiB * 1024L,
            MaximumRetries = 9,
            RetryMaximumDelay = TimeSpan.FromSeconds(15)
        };
    }

    public void ApplyPreferences(AppPreferences updated)
    {
        var clean = updated.Sanitized();
        var options = BuildTransferOptions(clean);
        options.Validate();
        clean.Save(preferencesPath);
        Preferences = clean;
        Coordinator?.Configure(options);
        PreferencesChanged?.Invoke();
    }

    public StoredDownload AddDownload(Uri url, string destination, bool startImmediately = true, bool resolveFilenameFromResponse = false, bool? singleConnection = null, string? expectedSha256 = null)
    {
        var coordinator = Coordinator ?? throw new InvalidOperationException(StartupError ?? "Download engine is not ready yet.");

        string? normalizedSha256 = null;
        if (!string.IsNullOrWhiteSpace(expectedSha256))
        {
            var trimmed = expectedSha256.Trim();
            if (trimmed.Length != 64 || !trimmed.All(Uri.IsHexDigit))
                throw new ArgumentException("Enter a 64-character SHA-256 hex checksum.", nameof(expectedSha256));
            normalizedSha256 = trimmed.ToLowerInvariant();
        }

        var task = coordinator.Add(
            url,
            destination,
            singleConnection: singleConnection ?? Preferences.PreferSingleConnection,
            resolveFilenameFromResponse: resolveFilenameFromResponse,
            addPaused: true);

        if (normalizedSha256 is not null)
            coordinator.SetExpectedSha256(task.Id, normalizedSha256);

        if (startImmediately)
            coordinator.Resume(task.Id);
        return coordinator.Get(task.Id);
    }

    public DuplicateMatch? FindDuplicate(Uri url, string destination)
    {
        var tasks = Coordinator?.GetTasks() ?? [];
        var fullDest = Path.GetFullPath(destination);
        var canonical = PageVideoTools.IsKnownVideoPage(url) ? PageVideoTools.CanonicalUrl(url) : url;

        var destMatches = tasks
            .Where(t => string.Equals(t.Destination, fullDest, StringComparison.OrdinalIgnoreCase))
            .OrderByDescending(t => t.State == DownloadState.Completed)
            .ToArray();

        var existingTask = destMatches.FirstOrDefault()
            ?? tasks.FirstOrDefault(t =>
                t.State is not (DownloadState.Cancelled or DownloadState.Failed) &&
                string.Equals(t.Url, canonical.AbsoluteUri, StringComparison.OrdinalIgnoreCase));

        var targetPath = existingTask?.Destination ?? fullDest;
        var fileExists = File.Exists(targetPath);
        if (existingTask is null && !fileExists)
            return null;

        var canReplace = (existingTask is null || existingTask.State == DownloadState.Completed)
            && !tasks.Any(t =>
                t.Id != existingTask?.Id &&
                t.State != DownloadState.Completed &&
                string.Equals(t.Destination, targetPath, StringComparison.OrdinalIgnoreCase));

        return new DuplicateMatch(targetPath, existingTask, fileExists, canReplace);
    }

    public string NextNumberedDestination(string destination, bool alwaysNumber = false, int maxFilenameLength = 0)
    {
        var full = Path.GetFullPath(destination);
        var folder = Path.GetDirectoryName(full)!;
        var stem = Path.GetFileNameWithoutExtension(full);
        var ext = Path.GetExtension(full);
        var tasks = Coordinator?.GetTasks() ?? [];

        var number = 2;
        string BuildCandidate(int n)
        {
            var suffix = $" ({n})";
            var currentStem = stem;
            if (maxFilenameLength > 0)
            {
                var maxStem = Math.Max(1, maxFilenameLength - suffix.Length - ext.Length);
                if (currentStem.Length > maxStem)
                {
                    currentStem = currentStem[..maxStem];
                    if (currentStem.Length > 0 && char.IsHighSurrogate(currentStem[^1]))
                        currentStem = currentStem[..^1];
                }
            }
            return Path.Combine(folder, $"{currentStem}{suffix}{ext}");
        }

        var candidate = alwaysNumber ? BuildCandidate(number++) : full;
        while (File.Exists(candidate) ||
               Directory.Exists(candidate) ||
               tasks.Any(t => string.Equals(t.Destination, candidate, StringComparison.OrdinalIgnoreCase)))
        {
            if (number > 10000)
                throw new IOException("Too many files have that name. Choose a different filename or folder.");
            candidate = BuildCandidate(number++);
        }
        return candidate;
    }

    public StoredDownload AddDownloadWithReplacement(
        Uri url,
        string targetDestination,
        Guid? oldTaskId,
        bool startImmediately = true,
        bool resolveFilenameFromResponse = false,
        bool? singleConnection = null,
        string? expectedSha256 = null)
    {
        var coordinator = Coordinator ?? throw new InvalidOperationException(StartupError ?? "Download engine is not ready yet.");
        var fullTarget = Path.GetFullPath(targetDestination);
        var stagedPath = NextNumberedDestination(fullTarget, alwaysNumber: true);

        var task = AddDownload(
            url,
            stagedPath,
            startImmediately: false,
            resolveFilenameFromResponse: false,
            singleConnection: singleConnection,
            expectedSha256: expectedSha256);

        coordinator.ConfigureDuplicateReplacement(task.Id, fullTarget, oldTaskId);
        if (startImmediately)
            coordinator.Resume(task.Id);
        return coordinator.Get(task.Id);
    }

    public Guid? RememberInspection(Uri url, MediaInfo info)
    {
        if (Coordinator is null)
            return null;
        var id = Guid.NewGuid();
        Coordinator.RememberMediaInspection(id, url, info);
        return id;
    }

    public StoredDownload AddMediaDownload(
        Uri url,
        string folder,
        string mediaFormat,
        string? youtubeFormat,
        string? title,
        string? filename,
        bool startImmediately,
        Guid? inspectionId)
    {
        var coordinator = Coordinator ?? throw new InvalidOperationException(StartupError ?? "Download engine is not ready yet.");
        var accepted = coordinator.AcceptBrowserDownload(
            Guid.NewGuid(),
            url,
            folder,
            mediaFormat: mediaFormat,
            youtubeFormat: youtubeFormat,
            title: title,
            filename: filename,
            startImmediately: startImmediately,
            inspectionId: inspectionId);
        return accepted.Task ?? coordinator.Get(accepted.TaskId);
    }

    public static bool IsYoutubePlaylistUrl(Uri url) =>
        url.Scheme is "http" or "https" &&
        url.IsDefaultPort &&
        url.Host is ("youtube.com" or "www.youtube.com" or "m.youtube.com" or "music.youtube.com") &&
        string.Equals(url.AbsolutePath, "/playlist", StringComparison.OrdinalIgnoreCase) &&
        url.Query.Contains("list=", StringComparison.OrdinalIgnoreCase);

    public static bool IsSpotifyTrackUrl(Uri url) =>
        url.Scheme == "https" &&
        url.IsDefaultPort &&
        string.Equals(url.Host, "open.spotify.com", StringComparison.OrdinalIgnoreCase) &&
        url.UserInfo.Length == 0 &&
        Regex.IsMatch(url.AbsolutePath, @"^/track/[A-Za-z0-9]{22}/?$");

    public static bool IsSpotifyCollectionUrl(Uri url) =>
        url.Scheme == "https" &&
        url.IsDefaultPort &&
        string.Equals(url.Host, "open.spotify.com", StringComparison.OrdinalIgnoreCase) &&
        url.UserInfo.Length == 0 &&
        Regex.IsMatch(url.AbsolutePath, @"^/(album|playlist)/[A-Za-z0-9]{22}/?$");

    public static string CreateUniqueSubfolder(string rootFolder, string? title, string fallback)
    {
        var root = Path.GetFullPath(rootFolder);
        Directory.CreateDirectory(root);

        var candidateName = string.IsNullOrWhiteSpace(title)
            ? fallback
            : DownloadCoordinator.NormalizeSuggestedFilename(title.Trim()) ?? fallback;
        var invalid = Path.GetInvalidFileNameChars();
        var cleaned = new string(candidateName.Select(ch => Array.IndexOf(invalid, ch) >= 0 ? '_' : ch).ToArray()).Trim(' ', '.');
        if (cleaned.Length > 80)
            cleaned = cleaned[..80].TrimEnd(' ', '.');
        if (string.IsNullOrWhiteSpace(cleaned))
            cleaned = fallback;

        var target = Path.Combine(root, cleaned);
        for (var number = 2; Directory.Exists(target) || File.Exists(target); number++)
            target = Path.Combine(root, $"{cleaned} ({number})");

        Directory.CreateDirectory(target);
        return target;
    }

    public IReadOnlyList<StoredDownload> QueueYoutubePlaylist(
        YoutubeTools.Playlist playlist,
        IReadOnlyList<YoutubeTools.PlaylistVideo> selectedVideos,
        string rootFolder,
        string format,
        bool startImmediately)
    {
        var coordinator = Coordinator ?? throw new InvalidOperationException(StartupError ?? "Download engine is not ready yet.");
        var available = selectedVideos.Where(v => v.VideoId is not null).ToArray();
        if (available.Length == 0)
            throw new InvalidOperationException("Select at least one available video from the playlist.");

        var targetFolder = CreateUniqueSubfolder(rootFolder, playlist.Title, "YouTube playlist");
        var media = format == "mp3" ? "mp3" : "mp4";
        var ytFormat = format == "1080" ? YoutubeTools.Playlist1080Format : null;
        var group = new YoutubePlaylistDownload(Guid.NewGuid(), playlist.Title, available.Length);

        var queuedIds = new List<Guid>(available.Length);
        foreach (var video in available)
        {
            var videoUri = new Uri("https://www.youtube.com/watch?v=" + video.VideoId);
            var accepted = coordinator.AcceptBrowserDownload(
                Guid.NewGuid(),
                videoUri,
                targetFolder,
                mediaFormat: media,
                title: video.Title,
                youtubeFormat: ytFormat,
                startImmediately: false,
                singleConnection: Preferences.PreferSingleConnection,
                youtubePlaylist: group);
            queuedIds.Add(accepted.TaskId);
        }

        if (startImmediately)
        {
            foreach (var id in queuedIds)
                coordinator.Resume(id);
        }

        return queuedIds.Select(coordinator.Get).ToArray();
    }

    public StoredDownload QueueSpotifyTrack(MusicMatch match, string folder, string format, bool startImmediately)
    {
        var coordinator = Coordinator ?? throw new InvalidOperationException(StartupError ?? "Download engine is not ready yet.");
        var accepted = coordinator.AcceptBrowserDownload(
            Guid.NewGuid(),
            match.Video,
            folder,
            mediaFormat: format,
            title: $"{match.Track.Artist} - {match.Track.Title}",
            startImmediately: startImmediately,
            singleConnection: Preferences.PreferSingleConnection,
            spotifyTrack: match.Track);
        return accepted.Task ?? coordinator.Get(accepted.TaskId);
    }

    public IReadOnlyList<StoredDownload> QueueSpotifyCollection(
        MusicMatching.Album album,
        IReadOnlyList<MusicMatch> matches,
        string[] unmatchedTitles,
        string sourceUrl,
        string rootFolder,
        string format,
        bool startImmediately)
    {
        var coordinator = Coordinator ?? throw new InvalidOperationException(StartupError ?? "Download engine is not ready yet.");
        if (matches.Count == 0)
            throw new InvalidOperationException("No matching audio streams could be found for the selected tracks.");

        var targetFolder = CreateUniqueSubfolder(rootFolder, album.Title, "Spotify collection");
        var group = new SpotifyCollection(Guid.NewGuid(), album.Title, matches.Count + unmatchedTitles.Length, unmatchedTitles, sourceUrl);

        var queuedIds = new List<Guid>(matches.Count);
        foreach (var match in matches)
        {
            var accepted = coordinator.AcceptBrowserDownload(
                Guid.NewGuid(),
                match.Video,
                targetFolder,
                mediaFormat: format,
                title: $"{match.Track.Artist} - {match.Track.Title}",
                startImmediately: false,
                singleConnection: Preferences.PreferSingleConnection,
                spotifyTrack: match.Track,
                spotifyCollection: group);
            queuedIds.Add(accepted.TaskId);
        }

        if (startImmediately)
        {
            foreach (var id in queuedIds)
                coordinator.Resume(id);
        }

        return queuedIds.Select(coordinator.Get).ToArray();
    }

    public SpotifyCollectionReviewSnapshot? GetSpotifyReviewSnapshot(Guid collectionId)
    {
        var coordinator = Coordinator;
        if (coordinator is null)
            return null;

        var members = coordinator.GetTasks()
            .Where(t => t.SpotifyCollection?.Id == collectionId)
            .ToArray();
        if (members.Length == 0)
            return null;

        var group = members[0].SpotifyCollection!;
        var fallbackArtist = members.Select(m => m.SpotifyTrack?.PrimaryArtist ?? m.SpotifyTrack?.Artist)
            .FirstOrDefault(a => !string.IsNullOrWhiteSpace(a)) ?? group.Name;

        var items = new List<SpotifyReviewItem>();
        foreach (var member in members.Where(m => m.State is DownloadState.Failed or DownloadState.Cancelled))
        {
            var track = member.SpotifyTrack;
            items.Add(new SpotifyReviewItem(
                member.Id,
                track?.Title ?? member.Filename,
                track?.Artist ?? fallbackArtist,
                track?.DurationMs,
                track?.SpotifyUrl,
                string.IsNullOrWhiteSpace(member.Message) ? member.State.ToString() : member.Message,
                IsUnmatched: false));
        }

        foreach (var unmatchedTitle in group.Unmatched.Distinct(StringComparer.OrdinalIgnoreCase))
        {
            items.Add(new SpotifyReviewItem(
                FailedTaskId: null,
                Title: unmatchedTitle,
                Artist: fallbackArtist,
                DurationMs: null,
                SpotifyTrackUrl: null,
                FailureReason: "No automatic YouTube match within ±5s",
                IsUnmatched: true));
        }

        return new SpotifyCollectionReviewSnapshot(collectionId, group.Name, group.SourceUrl, items);
    }

    public async Task ApproveSpotifyReviewCandidateAsync(
        Guid collectionId,
        SpotifyReviewItem item,
        Uri youtubeUrl,
        MusicMatching.Album? loadedAlbum,
        CancellationToken token = default)
    {
        var coordinator = Coordinator ?? throw new InvalidOperationException(StartupError ?? "Download engine is not ready yet.");
        var canonical = YoutubeTools.CanonicalUrl(youtubeUrl);

        if (item.FailedTaskId is Guid failedTaskId)
        {
            coordinator.ReplaceFailedSpotifySource(failedTaskId, canonical);
            return;
        }

        var members = coordinator.GetTasks()
            .Where(t => t.SpotifyCollection?.Id == collectionId)
            .ToArray();
        if (members.Length == 0)
            throw new InvalidOperationException("Spotify collection could not be found.");

        var group = members[0].SpotifyCollection!;
        var targetFolder = Path.GetDirectoryName(members[0].Destination) ?? EffectiveDownloadFolder;
        var format = members[0].MediaFormat is { Length: > 0 } fmt ? fmt : "mp3";

        MusicMatch match;
        var album = loadedAlbum;
        if (album is null && !string.IsNullOrWhiteSpace(group.SourceUrl))
            album = await MusicMatching.ReadAlbumAsync(group.SourceUrl, token);

        var albumTrack = album?.Tracks.FirstOrDefault(t => string.Equals(t.Title, item.Title, StringComparison.OrdinalIgnoreCase));
        if (album is not null && albumTrack is not null)
        {
            match = await MusicMatching.InspectReviewedVersionAsync(album, albumTrack.Title, canonical.AbsoluteUri, token);
        }
        else
        {
            var info = await YoutubeTools.InspectAsync(canonical, token);
            if (!info.HasAudio || info.Duration is not double seconds || !double.IsFinite(seconds) || seconds <= 0)
                throw new IOException("This video does not expose audio and a duration.");

            var sampleTrack = members.Select(m => m.SpotifyTrack).FirstOrDefault(t => t is not null);
            var artwork = album?.Artwork ?? sampleTrack?.Artwork;
            if (artwork is null)
                throw new IOException("Spotify collection metadata could not be loaded for this track.");

            var track = new SpotifyTrack(
                item.Title,
                item.Artist,
                (int)Math.Round(seconds * 1000),
                artwork,
                Album: album?.Title ?? sampleTrack?.Album ?? group.Name,
                AlbumArtist: album?.Artist ?? sampleTrack?.AlbumArtist,
                ReleaseDate: album?.ReleaseDate ?? sampleTrack?.ReleaseDate,
                PrimaryArtist: item.Artist.Split(',', 2)[0].Trim());
            match = new MusicMatch(track, canonical, info.Title ?? item.Title, seconds);
        }

        var updatedUnmatched = group.Unmatched
            .Where(x => !string.Equals(x, item.Title, StringComparison.OrdinalIgnoreCase))
            .ToArray();
        var updatedGroup = group with
        {
            Unmatched = updatedUnmatched,
            TrackCount = Math.Max(members.Length + 1, group.TrackCount)
        };

        coordinator.AcceptBrowserDownload(
            Guid.NewGuid(),
            match.Video,
            targetFolder,
            mediaFormat: format,
            title: $"{match.Track.Artist} - {match.Track.Title}",
            startImmediately: true,
            singleConnection: Preferences.PreferSingleConnection,
            spotifyTrack: match.Track,
            spotifyCollection: updatedGroup,
            approvedSpotifyVersion: true);

        coordinator.ResolveSpotifyCollectionUnmatched(collectionId, item.Title, skipped: false);
    }

    public async Task SkipSpotifyReviewItemAsync(Guid collectionId, SpotifyReviewItem item)
    {
        var coordinator = Coordinator ?? throw new InvalidOperationException(StartupError ?? "Download engine is not ready yet.");
        if (item.FailedTaskId is Guid failedTaskId)
        {
            await coordinator.RemoveAsync(failedTaskId, deletePartial: true);
            coordinator.DecrementSpotifyCollectionTrackCount(collectionId);
            return;
        }

        coordinator.ResolveSpotifyCollectionUnmatched(collectionId, item.Title, skipped: true);
    }

    public Task PauseAllAsync() => Coordinator?.PauseAllAsync() ?? Task.CompletedTask;

    public void ResumeAll() => Coordinator?.ResumeAll();

    public void OpenFile(string path)
    {
        if (!File.Exists(path))
            throw new FileNotFoundException("The completed file could not be found.", path);
        Process.Start(new ProcessStartInfo(path) { UseShellExecute = true });
    }

    public void OpenWith(string path)
    {
        if (!File.Exists(path))
            throw new FileNotFoundException("The completed file could not be found.", path);
        if (!OperatingSystem.IsWindows())
        {
            OpenFile(path);
            return;
        }

        var info = new ProcessStartInfo(Path.Combine(Environment.SystemDirectory, "rundll32.exe"))
        {
            UseShellExecute = false
        };
        info.ArgumentList.Add("shell32.dll,OpenAs_RunDLL");
        info.ArgumentList.Add(Path.GetFullPath(path));
        Process.Start(info);
    }

    public void RevealInFolder(string path)
    {
        var fullPath = Path.GetFullPath(path);
        if (File.Exists(fullPath) && OperatingSystem.IsWindows())
        {
            var start = new ProcessStartInfo("explorer.exe")
            {
                UseShellExecute = false
            };
            start.ArgumentList.Add($"/select,{fullPath}");
            Process.Start(start);
            return;
        }

        var folder = Directory.Exists(fullPath) ? fullPath : Path.GetDirectoryName(fullPath);
        if (string.IsNullOrWhiteSpace(folder) || !Directory.Exists(folder))
            throw new DirectoryNotFoundException("The download folder could not be found.");

        Process.Start(new ProcessStartInfo(folder) { UseShellExecute = true });
    }

    public async ValueTask DisposeAsync()
    {
        if (Coordinator is not null)
        {
            await Coordinator.DisposeAsync();
            Coordinator = null;
        }
    }
}
