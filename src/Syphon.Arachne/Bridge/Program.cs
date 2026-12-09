using Microsoft.Extensions.Caching.Memory;
using System.Net;
using System.Diagnostics;
using Microsoft.AspNetCore.Hosting.Server;
using Microsoft.AspNetCore.Hosting.Server.Features;
using Syphon.Engine;
using Syphon.Core;
using Syphon.BrowserBridge;
using System.Collections.Concurrent;

if (args.Length != 1 || Environment.GetEnvironmentVariable("SYPHON_ARACHNE_TOKEN") is not { Length: >= 32 } token)
    return 2;

await using var coordinator = await DownloadCoordinator.OpenAsync(args[0], new TransferOptions
{
    MaximumRetries = 9,
    RetryMaximumDelay = TimeSpan.FromSeconds(15)
});
var builder = WebApplication.CreateSlimBuilder();
builder.Logging.ClearProviders();
builder.WebHost.ConfigureKestrel(server => server.Listen(IPAddress.Loopback, 0));
await using var app = builder.Build();
app.Use(async (context, next) =>
{
    if (context.Request.Headers.Authorization != $"Bearer {token}")
    {
        context.Response.StatusCode = 401;
        return;
    }
    try { await next(); }
    catch (Exception ex) when (ex is ArgumentException or IOException or InvalidOperationException or KeyNotFoundException)
    {
        context.Response.StatusCode = 400;
        await context.Response.WriteAsJsonAsync(new { error = ex.Message });
    }
});

var updates = new QtUpdateDownload(app.Lifetime.ApplicationStopping);
app.MapGet("/updates", async Task<IResult> (string? skipped, CancellationToken cancellationToken) =>
{
    var version = Syphon.Desktop.ReleaseUpdates.CurrentVersion;
    try
    {
        var release = await Syphon.Desktop.ReleaseUpdates.CheckAsync(version, skipped, cancellationToken, qt: true);
        updates.RememberRelease(release);
        return Results.Ok(new { version, release });
    }
    catch (Exception error) when (error is HttpRequestException || error is OperationCanceledException && !cancellationToken.IsCancellationRequested)
    {
        return Results.Json(new { error = "Syphon could not reach GitHub Releases. Try again later." }, statusCode: 502);
    }
});
app.MapPost("/updates/download", IResult (string tag) =>
    updates.Start(tag) ? Results.Accepted() : Results.Conflict(new { error = "Check for an available installer before downloading." }));
app.MapGet("/updates/download", () => updates.Status);
app.MapPost("/updates/install", async Task<IResult> (CancellationToken token) =>
{
    try
    {
        await updates.InstallAsync(() => !coordinator.GetTasks().Any(task => task.State is
            DownloadState.Queued or DownloadState.Starting or DownloadState.Downloading or DownloadState.RetryWaiting or
            DownloadState.Pausing or DownloadState.Assembling or DownloadState.Publishing), token);
        return Results.NoContent();
    }
    catch (Exception error) when (error is IOException or UnauthorizedAccessException or
        System.ComponentModel.Win32Exception or System.Security.Cryptography.CryptographicException or System.Formats.Asn1.AsnContentException)
    {
        return Results.BadRequest(new { error = error.Message });
    }
});
app.MapPost("/updates/download/cancel", () =>
{
    updates.Cancel();
    return Results.NoContent();
});

var handoffs = new ConcurrentDictionary<Guid, BrowserHandoff>();
using var submissions = new SemaphoreSlim(1);
using var playlistReviews = new MemoryCache(new MemoryCacheOptions { SizeLimit = 32 });
app.MapPost("/youtube/playlist", async Task<IResult> (PlaylistLookup input, CancellationToken token) =>
{
    if (!Uri.TryCreate(input.Url, UriKind.Absolute, out var url))
        return Results.BadRequest(new { error = "Enter a YouTube playlist link." });
    var playlist = await YoutubeTools.InspectPlaylistAsync(url, token);
    var id = Guid.NewGuid();
    var review = new PlaylistReview(playlist.Title, playlist.Videos.ToDictionary(video => video.Position, video => (Guid.NewGuid(), video)));
    playlistReviews.Set(id, review, new MemoryCacheEntryOptions { Size = 1, AbsoluteExpirationRelativeToNow = TimeSpan.FromMinutes(30) });
    return Results.Ok(new { id, playlist.Title, videos = playlist.Videos.Select(video => new
    {
        video.Position, video.Title, video.Duration, available = video.VideoId is not null
    }) });
});
app.MapPost("/youtube/playlist/queue", async Task<IResult> (PlaylistQueue input, CancellationToken token) =>
{
    if (input.Folder is null || !Path.IsPathFullyQualified(input.Folder) ||
        input.Format is not ("best" or "1080" or "mp3") || input.Positions is not { Length: > 0 })
        return Results.BadRequest(new { error = "Choose videos, a format and an absolute destination folder." });
    if (!playlistReviews.TryGetValue(input.Id, out PlaylistReview? review) || review is null)
        return Results.BadRequest(new { error = "This playlist review expired. Review the playlist again." });
    var positions = input.Positions.Distinct().Order().ToArray();
    if (positions.Any(position => !review.Entries.TryGetValue(position, out var entry) || entry.Video.VideoId is null))
        return Results.BadRequest(new { error = "Select only available videos." });
    var folder = Path.GetFullPath(input.Folder);
    var media = input.Format == "mp3" ? "mp3" : "mp4";
    await submissions.WaitAsync(token);
    try
    {
        token.ThrowIfCancellationRequested();
        if (review.Destination is { } previous &&
            (!string.Equals(previous.Root, folder, StringComparison.OrdinalIgnoreCase) || previous.Format != input.Format ||
                !previous.Positions.SequenceEqual(positions)))
            return Results.Conflict(new { error = "Retry with the same videos, format and folder, or open a new playlist review." });
        if (review.Destination is null)
        {
            var name = CollectionFolderName(review.Title, "YouTube playlist");
            var target = Path.Combine(folder, name);
            for (var number = 2; Directory.Exists(target) || File.Exists(target); number++)
                target = Path.Combine(folder, $"{name} ({number})");
            Directory.CreateDirectory(target);
            review.Destination = new PlaylistDestination(folder, target, input.Format, positions);
        }
        var group = new YoutubePlaylistDownload(input.Id, review.Title, positions.Length);
        var saved = new List<Guid>(positions.Length);
        foreach (var position in positions)
        {
            var (requestId, video) = review.Entries[position];
            var url = new Uri("https://www.youtube.com/watch?v=" + video.VideoId);
            var accepted = coordinator.AcceptBrowserDownload(requestId, url, review.Destination.Folder, mediaFormat: media, title: video.Title,
                youtubeFormat: input.Format == "1080" ? YoutubeTools.Playlist1080Format : null,
                startImmediately: false, youtubePlaylist: group);
            if (input.Start && accepted.Task is { State: DownloadState.Paused } task &&
                !review.StartedTasks.Contains(task.Id))
                saved.Add(task.Id);
        }
        foreach (var taskId in saved)
        {
            coordinator.Resume(taskId);
            review.StartedTasks.Add(taskId);
        }
        return Results.Ok(new { added = positions.Length });
    }
    finally { submissions.Release(); }
});
await using var browser = OperatingSystem.IsWindows() &&
    Environment.GetEnvironmentVariable("SYPHON_QT_BROWSER_PIPE") is { Length: > 0 } pipeName
    ? new BrowserPipeServer(pipeName, HandleBrowserRequest) : null;

using var activation = OperatingSystem.IsWindows() &&
    Environment.GetEnvironmentVariable("SYPHON_QT_BROWSER_PIPE") is { Length: > 0 } activationPipe &&
    EventWaitHandle.TryOpenExisting(@"Local\Syphon.Qt.Activate." + activationPipe, out var activationEvent)
    ? activationEvent : null;
using var setupClose = OperatingSystem.IsWindows() &&
    Environment.GetEnvironmentVariable("SYPHON_QT_BROWSER_PIPE") is { Length: > 0 } setupClosePipe &&
    EventWaitHandle.TryOpenExisting(@"Local\Syphon.Qt.SetupClose." + setupClosePipe, out var setupCloseEvent)
    ? setupCloseEvent : null;
app.MapPost("/window/activation", () => new
{
    restore = activation?.WaitOne(0) == true,
    closeForSetup = setupClose?.WaitOne(0) == true
});

app.MapGet("/browser/extension-folder", IResult () =>
{
    for (var directory = new DirectoryInfo(AppContext.BaseDirectory);
         directory is not null; directory = directory.Parent)
    {
        var extensions = Path.Combine(directory.FullName, "extensions");
        foreach (var folder in new[] { extensions, Path.Combine(extensions, "syphon") })
        {
            if (File.Exists(Path.Combine(folder, "manifest.json")))
                return Results.Ok(new { path = folder, url = new Uri(folder + Path.DirectorySeparatorChar).AbsoluteUri });
        }
    }
    return Results.NotFound(new { error = "The extension folder was not found. Use Syphon Setup to install browser integration." });
});

app.MapGet("/browser/pending", () => handoffs.Values.OrderBy(item => item.ReceivedAt)
    .Select(item => new { item.Request.RequestId, item.Request.Url, item.Filename, item.Request.Quality, sourcePage = item.Request.SourcePage ?? item.Request.Url }));
app.MapPost("/browser/{id:guid}/cancel", (Guid id) =>
{
    if (handoffs.TryGetValue(id, out var handoff))
        handoff.Reply.TrySetResult(new(1, id, "cancelled", null, "Download cancelled."));
    return Results.NoContent();
});

async Task<BrowserReply> HandleBrowserRequest(BrowserRequest request, CancellationToken cancellationToken)
{
    var id = request.RequestId;
    if (request.Action == "ping")
        return new(1, id, "ready", null, "Syphon is ready.");
    if (coordinator.BrowserStatus(id) is { } existing)
        return BrowserReceipt(id, existing);
    if (request.Action == "status")
        return new(1, id, "not_found", null, "No download was accepted for this request.");
    if (request.Action == "media-inspect")
    {
        try
        {
            var source = new Uri(request.Url!);
            var info = request.Context is null ? await MediaTools.InspectAsync(source, cancellationToken)
                : await YoutubeTools.InspectWithContextAsync(PageVideoTools.CanonicalUrl(source), request.Context, cancellationToken);
            if (request.Context is null && info.Qualities.Any(choice => choice.ResolveAtDownload))
            {
                try { info = await MediaTools.InspectAsync(source, cancellationToken, boundedProbe: true, fast: false); }
                catch (IOException) { /* Keep advertised qualities when stream indexes cannot be prepared. */ }
            }
            if (request.Context is null) coordinator.RememberMediaInspection(id, source, info);
            return new(1, id, "ready", null, info.Message, Media: info);
        }
        catch (Exception ex) when (ex is IOException or HttpRequestException or ArgumentException or System.Xml.XmlException or System.Text.Json.JsonException)
        {
            return new(1, id, "rejected", null, ex is IOException ? ex.Message : "This media source could not be inspected.");
        }
    }
    if (request.Action != "download")
        return new(1, id, "rejected", null, "This browser action is not available in the Qt app.");
    if (!Uri.TryCreate(request.Url, UriKind.Absolute, out var url) ||
        url.Scheme is not ("http" or "https") || url.UserInfo.Length > 0)
        return new(1, id, "rejected", null, "This browser link is not a valid HTTP(S) download URL.");
    var isVideo = request.Format is not null || PageVideoTools.IsKnownVideoPage(url);
    var browserFilename = isVideo || request.SuggestedFilename is null
        ? null : DownloadCoordinator.NormalizeSuggestedFilename(request.SuggestedFilename);
    if (!request.ShowOptions && !isVideo)
    {
        await submissions.WaitAsync(cancellationToken);
        try
        {
            var folder = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), "Downloads");
            var accepted = coordinator.AcceptBrowserDownload(id, url, folder,
                filename: browserFilename, context: request.Context, categorize: true,
                resolveFilenameFromResponse: browserFilename is null);
            coordinator.SetSourcePage(accepted.TaskId, request.SourcePage);
            return BrowserReceipt(id, accepted);
        }
        catch (Exception ex) when (ex is ArgumentException or IOException or InvalidOperationException or UnauthorizedAccessException)
        {
            return new(1, id, "rejected", null, "Syphon could not add this browser download.");
        }
        finally { submissions.Release(); }
    }
    var handoff = handoffs.GetOrAdd(id, _ => new(request, browserFilename ?? DownloadCoordinator.SuggestedBrowserFilename(url, request.Format, request.Title, request.VideoStream, request.YoutubeFormat)));
    if (handoff.Request.Url != request.Url)
        return new(1, id, "rejected", null, "This request ID belongs to a different link.");
    try { return await handoff.Reply.Task.WaitAsync(cancellationToken); }
    finally { handoffs.TryRemove(new KeyValuePair<Guid, BrowserHandoff>(id, handoff)); }
}

static BrowserReply BrowserReceipt(Guid id, BrowserAcceptance accepted) => new(1, id,
    accepted.Removed ? "removed" : "accepted", accepted.TaskId,
    accepted.Removed ? "The download was removed." : "Added to Syphon.", accepted.Task?.State.ToString());

app.MapGet("/tasks", async () =>
{
    await submissions.WaitAsync();
    try
    {
        var snapshot = coordinator.GetTasks();
        var tasks = snapshot.Where(task => task.SpotifyCollection is null && task.YoutubePlaylist is null)
            .Select(task => (object)new
{
    task.Id, task.Filename, task.Received, task.Total, task.EstimatedTotal, task.BytesPerSecond, task.MediaFormat,
    sourcePage = task.SourcePage ?? task.Url,
    message = DownloadRecovery.Describe(task)?.Summary ?? task.Message, recovery = DownloadRecovery.Describe(task),
    folderUrl = new Uri(Path.GetDirectoryName(task.Destination)! + Path.DirectorySeparatorChar).AbsoluteUri,
    state = task.State.ToString(), task.RestartRequired,
    needsFreshBrowserLink = DownloadCoordinator.NeedsFreshBrowserLink(task),
    canOpenWith = OperatingSystem.IsWindows(),
    pauseLosesProgress = PauseLosesProgress(task),
    completedFile = task.State == DownloadState.Completed && task.ReplacementTarget is null && File.Exists(task.Destination)
        ? new { path = task.Destination, url = new Uri(task.Destination).AbsoluteUri,
            folderUrl = new Uri(Path.GetDirectoryName(task.Destination)! + Path.DirectorySeparatorChar).AbsoluteUri }
        : null
}).ToList();
        tasks.AddRange(snapshot.Where(task => task.SpotifyCollection is not null)
            .GroupBy(task => task.SpotifyCollection!.Id).Select(GroupSnapshot));
        tasks.AddRange(snapshot.Where(task => task.YoutubePlaylist is not null)
            .GroupBy(task => task.YoutubePlaylist!.Id).Select(PlaylistSnapshot));
        return tasks;
    }
    finally { submissions.Release(); }
});

static bool PauseLosesProgress(StoredDownload task) =>
    task.Received > 0 && (task.State is DownloadState.Downloading or DownloadState.Assembling or DownloadState.RetryWaiting)
    && !DownloadCoordinator.CanRetainProgressOnPause(task);

static object PlaylistSnapshot(IGrouping<Guid, StoredDownload> videos)
{
    var group = videos.First().YoutubePlaylist!;
    var folder = Path.GetDirectoryName(videos.First().Destination)!;
    var folderUrl = new Uri(folder + Path.DirectorySeparatorChar).AbsoluteUri;
    var completed = videos.Count(video => video.State == DownloadState.Completed);
    var failed = videos.Count(video => video.State == DownloadState.Failed);
    var cancelled = videos.Count(video => video.State == DownloadState.Cancelled);
    var allSaved = completed == group.VideoCount;
    var state = videos.Any(video => video.State is DownloadState.Starting or DownloadState.Downloading
        or DownloadState.RetryWaiting or DownloadState.Assembling) ? DownloadState.Downloading :
        videos.Any(video => video.State == DownloadState.Publishing) ? DownloadState.Publishing :
        videos.Any(video => video.State == DownloadState.Queued) ? DownloadState.Queued :
        allSaved ? DownloadState.Completed : cancelled > 0 ? DownloadState.Cancelled : failed > 0 ? DownloadState.Failed : DownloadState.Paused;
    var message = $"{completed} of {group.VideoCount} videos saved";
    if (failed > 0) message += $" · {failed} failed";
    if (cancelled > 0) message += $" · {cancelled} cancelled";
    return new
    {
        Id = group.Id, Filename = group.Title, state = state.ToString(), Message = message, folderUrl,
        Received = videos.Sum(video => video.Received), BytesPerSecond = videos.Sum(video => video.BytesPerSecond),
        collection = true, collectionTracks = group.VideoCount, completedTracks = completed, failedTracks = failed,
        pauseLosesProgress = videos.Any(PauseLosesProgress),
        RestartRequired = videos.Any(video => video.RestartRequired), canOpenWith = false,
        completedFile = allSaved && Directory.Exists(folder) ? new { path = folder, url = folderUrl, folderUrl } : null
    };
}

static object GroupSnapshot(IGrouping<Guid, StoredDownload> tracks)
{
    var group = tracks.First().SpotifyCollection!;
    var folder = Path.GetDirectoryName(tracks.First().Destination)!;
    var completed = tracks.Count(track => track.State == DownloadState.Completed);
    var failed = tracks.Count(track => track.State == DownloadState.Failed);
    var cancelled = tracks.Count(track => track.State == DownloadState.Cancelled);
    var allSaved = completed == tracks.Count();
    var state = tracks.Any(track => track.State == DownloadState.Publishing) ? DownloadState.Publishing :
        tracks.Any(track => track.State is DownloadState.Starting or DownloadState.Downloading or DownloadState.Assembling or DownloadState.RetryWaiting) ? DownloadState.Downloading :
        tracks.Any(track => track.State == DownloadState.Queued) ? DownloadState.Queued :
        allSaved ? DownloadState.Completed : cancelled > 0 ? DownloadState.Cancelled : failed > 0 ? DownloadState.Failed : DownloadState.Paused;
    var folderUrl = new Uri(folder + Path.DirectorySeparatorChar).AbsoluteUri;
    var message = $"{completed} of {group.TrackCount} tracks saved";
    if (failed > 0) message += $" · {failed} failed";
    if (cancelled > 0) message += $" · {cancelled} cancelled";
    var recovered = tracks.Where(track => track.ApprovedSpotifyVersion && track.State == DownloadState.Completed)
        .Select(track => track.SpotifyTrack!.Title).ToHashSet(StringComparer.Ordinal);
    var unmatched = group.Unmatched.Where(title => !recovered.Contains(title))
        .Concat(tracks.Where(IsFailedSpotifyTrack).Select(track => track.SpotifyTrack!.Title))
        .Distinct(StringComparer.Ordinal).ToArray();
    if (unmatched.Length > 0) message += $" · {unmatched.Length} need review";
    return new
    {
        Id = group.Id, Filename = group.Name, state = state.ToString(), Message = message,
        Received = tracks.Sum(track => track.Received), BytesPerSecond = tracks.Sum(track => track.BytesPerSecond),
        collection = true, collectionTracks = tracks.Count(), completedTracks = completed, failedTracks = failed, unmatched, failedTrackTitles = tracks.Where(IsFailedSpotifyTrack).Select(track => track.SpotifyTrack!.Title), sourceUrl = group.SourceUrl, reviewFolder = new { path = folder, folderUrl },
        pauseLosesProgress = tracks.Any(PauseLosesProgress),
        RestartRequired = tracks.Any(track => track.RestartRequired), canOpenWith = false,
        completedFile = allSaved && Directory.Exists(folder) ? new { path = folder, url = folderUrl, folderUrl } : null
    };
}

using var musicMatches = new Microsoft.Extensions.Caching.Memory.MemoryCache(
    new Microsoft.Extensions.Caching.Memory.MemoryCacheOptions { SizeLimit = 4096 });
app.MapPost("/music/track", async (MusicLookup input, CancellationToken cancellationToken) =>
    Results.Ok(await MusicMatching.ReadTrackAsync(input.Url, cancellationToken)));
app.MapPost("/music/album", async (MusicLookup input, CancellationToken cancellationToken) =>
{
    var album = await MusicMatching.ReadAlbumAsync(input.Url, cancellationToken);
    musicMatches.Set(input.Url, album, new MemoryCacheEntryOptions
        { Size = 1, SlidingExpiration = TimeSpan.FromMinutes(10) });
    var cover = album.Artwork is null ? null : await MusicMatching.PreviewArtworkAsync(album.Artwork, cancellationToken);
    return Results.Ok(new { album.Title, album.Tracks, album.Kind, album.Artist, album.ReleaseDate, album.Artwork, artworkPreview = cover });
});
app.MapPost("/music/match", async Task<IResult> (MusicLookup input, CancellationToken cancellationToken) =>
{
    MusicMatch? match;
    if (input.AlbumUrl is { } albumUrl)
    {
        if (!musicMatches.TryGetValue(albumUrl, out MusicMatching.Album? album) || album is null)
            return Results.BadRequest(new { error = "Reload the Spotify album before matching its tracks." });
        match = await MusicMatching.FindAlbumTrackAsync(album, input.Url, cancellationToken);
    }
    else
        match = await MusicMatching.FindAsync(input.Url, cancellationToken);
    if (match is null) return Results.BadRequest(new { error = $"No reliable match within {MusicMatching.DurationToleranceSeconds} seconds." });
    var id = Guid.NewGuid();
    musicMatches.Set(id, new PreparedMusic(input.Url, input.AlbumUrl, match), new Microsoft.Extensions.Caching.Memory.MemoryCacheEntryOptions
        { Size = 1, AbsoluteExpirationRelativeToNow = TimeSpan.FromHours(2) });
    return Results.Ok(new { id, match.Track, match.VideoTitle, match.VideoSeconds,
        filename = DownloadCoordinator.SuggestedBrowserFilename(match.Video, "mp3", match.Track.Artist + " - " + match.Track.Title) });
});

static bool IsFailedSpotifyTrack(StoredDownload task) => task.SpotifyTrack is not null &&
    task.State is DownloadState.Failed or DownloadState.Cancelled;

app.MapPost("/music/review/{id:guid}", async Task<IResult> (Guid id, ReviewMusic input, CancellationToken token) =>
{
    var members = coordinator.GetTasks().Where(task => task.SpotifyCollection?.Id == id).ToArray();
    var group = members.FirstOrDefault()?.SpotifyCollection;
    var failedTrack = members.FirstOrDefault(task => IsFailedSpotifyTrack(task) && task.SpotifyTrack!.Title == input.Title);
    if (group is null || (failedTrack is null && !group.Unmatched.Contains(input.Title)))
        return Results.BadRequest(new { error = "Choose a track that needs review." });
    int? position = null;
    MusicMatch match;
    if (failedTrack?.SpotifyTrack is { } track)
        match = await MusicMatching.InspectReviewedVersionAsync(track, input.VideoUrl, token);
    else
    {
        var source = group.SourceUrl ?? input.SourceUrl;
        if (string.IsNullOrWhiteSpace(source))
            return Results.BadRequest(new { error = "Paste the original Spotify collection link." });
        var album = await MusicMatching.ReadAlbumAsync(source, token);
        if (group.SourceUrl is null && !group.Name.Contains(album.Title, StringComparison.OrdinalIgnoreCase))
            return Results.BadRequest(new { error = "Use the Spotify link for this collection." });
        match = await MusicMatching.InspectReviewedVersionAsync(album, input.Title, input.VideoUrl, token);
        if (match.Track.SpotifyUrl is { } trackUrl)
            position = SpotifyJobs.Positions(album.Tracks.Select(track => track.Url)).GetValueOrDefault(trackUrl);
    }
    var reviewId = Guid.NewGuid();
    musicMatches.Set(reviewId, (id, match, failedTrack?.Id, position), new MemoryCacheEntryOptions
        { Size = 1, AbsoluteExpirationRelativeToNow = TimeSpan.FromMinutes(10) });
    return Results.Ok(new { id = reviewId, match.Track.DurationMs, match.VideoSeconds, match.VideoTitle, match.Video });
});

app.MapPost("/music/review/{id:guid}/approve", async Task<IResult> (Guid id, ApproveMusic input) =>
{
    if (!musicMatches.TryGetValue(input.Id, out (Guid GroupId, MusicMatch Match, Guid? FailedTrackId, int? Position) review) || review.GroupId != id)
        return Results.BadRequest(new { error = "Check the YouTube link again before approving it." });
    await submissions.WaitAsync();
    try
    {
        var members = coordinator.GetTasks().Where(task => task.SpotifyCollection?.Id == id).ToArray();
        var group = members.FirstOrDefault()?.SpotifyCollection;
        var match = review.Match;
        if (review.FailedTrackId is Guid failedId)
        {
            if (!members.Any(task => task.Id == failedId && IsFailedSpotifyTrack(task)))
                return Results.BadRequest(new { error = "This track is no longer failed." });
            coordinator.ReplaceFailedSpotifySource(failedId, match.Video);
            musicMatches.Remove(input.Id);
            return Results.Ok(new { added = true });
        }
        if (group is null || !group.Unmatched.Contains(match.Track.Title))
            return Results.BadRequest(new { error = "This track is no longer available for review." });
        if (members.Any(task => task.ApprovedSpotifyVersion && task.SpotifyTrack?.Title == match.Track.Title))
            return Results.BadRequest(new { error = "This track is already queued. Use Resume on the collection if it failed." });
        var folder = Path.GetDirectoryName(members[0].Destination)!;
        var filename = SpotifyJobs.Filename(match, review.Position);
        coordinator.AcceptBrowserDownload(input.Id, match.Video, folder, mediaFormat: "mp3", filename: filename,
            spotifyTrack: match.Track, spotifyCollection: group, approvedSpotifyVersion: true);
        musicMatches.Remove(input.Id);
        return Results.Ok(new { added = true });
    }
    finally { submissions.Release(); }
});

var spotifyJobs = new SpotifyJobs(args[0], coordinator, submissions);
app.MapPost("/music/jobs", async Task<IResult> (NewSpotifyJob input, CancellationToken token) =>
{
    if (input.Id == Guid.Empty || !Path.IsPathFullyQualified(input.Folder))
        return Results.BadRequest(new { error = "Choose a valid job ID and save folder." });
    if (spotifyJobs.Read(input.Id) is { } existing)
        return SameSpotifyJob(existing, input);
    var album = await MusicMatching.ReadAlbumAsync(input.Url, token);
    await submissions.WaitAsync(token);
    try
    {
        if (spotifyJobs.Read(input.Id) is { } prior)
            return SameSpotifyJob(prior, input);
        var name = SpotifyFolderName(album);
        var root = Path.GetFullPath(input.Folder);
        var folder = Path.Combine(root, name);
        for (var number = 2; Directory.Exists(folder) || File.Exists(folder); number++)
            folder = Path.Combine(root, $"{name} ({number})");
        Directory.CreateDirectory(folder);
        var songs = album.Tracks.DistinctBy(track => track.Url)
            .Select(track => new SpotifyJobs.Song(Guid.NewGuid(), track.Title, track.Url)).ToArray();
        var job = new SpotifyJobs.Job(input.Id, input.Url, folder, input.Start, album, songs);
        spotifyJobs.Save(job);
        return Results.Accepted($"/music/jobs/{input.Id}", SpotifyJobStatus(job));
    }
    finally { submissions.Release(); }
});

app.MapGet("/music/jobs", () => spotifyJobs.List().Select(SpotifyJobStatus).ToArray());
app.MapGet("/music/jobs/{id:guid}", IResult (Guid id) => spotifyJobs.Read(id) is { } job
    ? Results.Ok(SpotifyJobStatus(job)) : Results.NotFound());
app.MapPost("/music/jobs/{id:guid}/retry", async Task<IResult> (Guid id) =>
{
    await submissions.WaitAsync();
    try
    {
        if (spotifyJobs.Read(id) is not { } job) return Results.NotFound();
        if (job.State == "Failed") spotifyJobs.Save(job = job with { State = "Matching", Error = null });
        return Results.Ok(SpotifyJobStatus(job));
    }
    finally { submissions.Release(); }
});

static object SpotifyJobStatus(SpotifyJobs.Job job) => new
{
    job.Id, job.Folder, job.State, job.Error, total = job.Songs.Length,
    checkedTracks = job.Songs.Count(song => song.Checked),
    matched = job.Songs.Count(song => song.Match is not null),
    unmatched = job.Songs.Where(song => song.Checked && song.Match is null).Select(song => song.Title)
};

static IResult SameSpotifyJob(SpotifyJobs.Job job, NewSpotifyJob input) =>
    job.Url == input.Url && job.Start == input.Start &&
    string.Equals(Path.TrimEndingDirectorySeparator(Path.GetFullPath(input.Folder)), Path.GetDirectoryName(job.Folder), StringComparison.OrdinalIgnoreCase)
        ? Results.Ok(SpotifyJobStatus(job)) : Results.Conflict(new { error = "This job ID already belongs to a different request." });

app.MapPost("/music/collection", async Task<IResult> (QueueMusicCollection input) =>
{
    if (!Path.IsPathFullyQualified(input.Folder) || input.MatchIds is not { Length: > 0 } ||
        !musicMatches.TryGetValue(input.Url, out MusicMatching.Album? album) || album is null)
        return Results.BadRequest(new { error = "Choose a save folder and load the Spotify collection again." });
    var matches = new List<(Guid Id, PreparedMusic Item)>();
    foreach (var id in input.MatchIds.Distinct())
    {
        if (!musicMatches.TryGetValue(id, out PreparedMusic? item) || item is null || item.AlbumUrl != input.Url)
            return Results.BadRequest(new { error = "A Spotify match expired. Try matching the collection again." });
        matches.Add((id, item));
    }

    var name = SpotifyFolderName(album);
    var root = Path.GetFullPath(input.Folder);
    var groupId = matches[0].Id;
    await submissions.WaitAsync();
    try
    {
        if (coordinator.GetTasks().Any(task => task.SpotifyCollection?.Id == groupId))
            return Results.Ok(new { id = groupId });
        if (matches.Any(entry => coordinator.BrowserStatus(entry.Id) is not null))
            return Results.BadRequest(new { error = "A matching request has already been used. Match the collection again." });
        var matchedUrls = matches.Select(entry => entry.Item.Url).ToHashSet(StringComparer.Ordinal);
        var songs = album.Tracks.DistinctBy(track => track.Url).ToArray();
        var skipped = songs.Where(track => !matchedUrls.Contains(track.Url)).Select(track => track.Title).ToArray();
        var folder = Path.Combine(root, name);
        var used = coordinator.GetTasks().Select(task => Path.GetDirectoryName(task.Destination)).ToHashSet(StringComparer.OrdinalIgnoreCase);
        for (var number = 2; used.Contains(folder) || File.Exists(folder) || Directory.Exists(folder); number++)
            folder = Path.Combine(root, $"{name} ({number})");
        Directory.CreateDirectory(folder);
        var group = new SpotifyCollection(groupId, Path.GetFileName(folder), songs.Length, skipped, input.Url, SpotifyJobs.Positions(album.Tracks.Select(track => track.Url)));
        var added = new List<Guid>();
        try
        {
            foreach (var (id, item) in matches.DistinctBy(entry => entry.Item.Url))
            {
                var track = item.Match.Track;
                var filename = SpotifyJobs.Filename(item.Match, group.Positions?.GetValueOrDefault(item.Url));
                var saved = coordinator.AcceptBrowserDownload(id, item.Match.Video, folder, mediaFormat: "mp3",
                    filename: filename, startImmediately: false, spotifyTrack: track, spotifyCollection: group);
                added.Add(saved.TaskId);
            }
        }
        catch
        {
            foreach (var id in added)
                await coordinator.RemoveAsync(id);
            throw;
        }
        if (input.Start)
            foreach (var id in added) coordinator.Resume(id);
        return Results.Ok(new { id = groupId, added = added.Count, skipped });
    }
    finally { submissions.Release(); }
});

static string SpotifyFolderName(MusicMatching.Album album)
{
    var artist = album.Artist?.Trim();
    var year = album.ReleaseDate is { Length: >= 4 } date && date.Take(4).All(char.IsAsciiDigit) ? $" ({date[..4]})" : "";
    var title = album.Kind == "album" && !string.IsNullOrWhiteSpace(artist) ? $"{artist} - {album.Title}{year}" : album.Title;
    return CollectionFolderName(title);
}
 
static string CollectionFolderName(string title, string fallback = "Spotify collection")
{
    const string invalid = "<>:\"/\\|?*";
    var safe = new string(title.Select(c => char.IsControl(c) || invalid.Contains(c) ? '_' : c).ToArray()).Trim().TrimEnd('.');
    if (safe.Length > 120)
    {
        var year = System.Text.RegularExpressions.Regex.Match(safe, @" \(\d{4}\)$").Value;
        var length = 120 - year.Length;
        if (char.IsHighSurrogate(safe[length - 1])) length--;
        safe = safe[..length].TrimEnd(' ', '.') + year;
    }
    if (safe.Length == 0) return fallback;
    if (OperatingSystem.IsWindows() && System.Text.RegularExpressions.Regex.IsMatch(safe, @"^(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])(?:\.|$)", System.Text.RegularExpressions.RegexOptions.IgnoreCase))
        safe = "_" + safe;
    return safe;
}

app.MapPost("/media/filename", async Task<IResult> (MusicLookup input, CancellationToken token) =>
{
    if (!Uri.TryCreate(input.Url, UriKind.Absolute, out var url) ||
        url.Scheme is not ("http" or "https") || url.UserInfo.Length > 0 || url.AbsoluteUri.Length > 8192)
        return Results.BadRequest(new { error = "Use an HTTP(S) link without embedded credentials." });
    try
    {
        if (OkVideoSource(url) is not { } video)
            return Results.Ok(await DownloadPreviewReader.ReadAsync(url, token));
        var info = await MediaTools.InspectAsync(video, token);
        return Results.Ok(new { filename = DownloadCoordinator.SuggestedBrowserFilename(video, "mp4", info.Title) });
    }
    catch (Exception ex) when (ex is IOException or HttpRequestException or ArgumentException or System.Text.Json.JsonException)
    {
        return Results.UnprocessableEntity(new { error = "Could not look up the video title." });
    }
});

app.MapPost("/tasks", async Task<IResult> (NewDownload input) =>
{
    MusicMatch? music = null;
    if (input.MusicMatchId is Guid musicId)
    {
        if (input.BrowserRequestId is not null || !musicMatches.TryGetValue(musicId, out PreparedMusic? prepared)
            || prepared is null || prepared.Url != input.Url)
            return Results.BadRequest(new { error = "Find the Spotify track match again." });
        music = prepared.Match;
    }
    else if (Uri.TryCreate(input.Url, UriKind.Absolute, out var spotifyUrl) && spotifyUrl.Host == "open.spotify.com")
        return Results.BadRequest(new { error = "Find a match for the Spotify track first." });
    var destination = input.Destination;
    if (input.Folder is { } folder && input.Filename is { Length: > 0 } filename)
    {
        if (!Path.IsPathFullyQualified(folder) || filename is "." or ".." ||
            filename.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0 ||
            filename.Contains('/') || filename.Contains('\\'))
            return Results.BadRequest(new { error = "Enter a valid file name and an absolute folder path." });
        destination = Path.Combine(folder, filename);
    }
    if (!Uri.TryCreate(music?.Video.AbsoluteUri ?? input.Url, UriKind.Absolute, out var url) || destination is null || !Path.IsPathFullyQualified(destination))
        return Results.BadRequest(new { error = "Enter an HTTP(S) URL and a full destination file path." });
    var okVideo = music is null && input.BrowserRequestId is null ? OkVideoSource(url) : null;
    if (okVideo is not null)
        url = okVideo;
    var directManifest = music is null && input.BrowserRequestId is null &&
        url.Scheme is "http" or "https" && MediaTools.IsManifestUrl(url.AbsoluteUri);
    if (okVideo is not null || directManifest)
        destination = Path.ChangeExtension(destination, ".mp4");
    destination = Path.GetFullPath(destination);
    await submissions.WaitAsync();
    try
    {
        BrowserHandoff? handoff = null;
        if (input.BrowserRequestId is Guid browserId &&
            (!handoffs.TryGetValue(browserId, out handoff) || handoff.Reply.Task.IsCompleted ||
             !string.Equals(handoff.Request.Url, input.Url, StringComparison.Ordinal)))
            return Results.BadRequest(new { error = "The browser request expired or its URL changed. Retry from the extension." });

        StoredDownload AddDownload(string target, bool allowResponseName = true)
        {
            if (music is not null)
                return coordinator.AcceptBrowserDownload(input.MusicMatchId!.Value, url, Path.GetDirectoryName(target)!,
                    mediaFormat: "mp3", filename: Path.GetFileName(target), startImmediately: false, spotifyTrack: music.Track).Task!;
            if (okVideo is not null || directManifest)
                return coordinator.AcceptBrowserDownload(Guid.NewGuid(), url, Path.GetDirectoryName(target)!,
                    mediaFormat: "mp4", filename: Path.GetFileName(target), startImmediately: false).Task!;
            if (handoff is null)
                return coordinator.Add(url, target, input.SingleConnection, input.AutomaticFilename && allowResponseName, addPaused: true);
            var browserRequest = handoff.Request;
            return coordinator.AcceptBrowserDownload(browserRequest.RequestId, url, Path.GetDirectoryName(target)!,
                mediaFormat: browserRequest.Format, videoStream: browserRequest.VideoStream, audioStream: browserRequest.AudioStream,
                youtubeFormat: browserRequest.YoutubeFormat, title: browserRequest.Title, qualityHeight: browserRequest.QualityHeight,
                filename: Path.GetFileName(target), startImmediately: false, singleConnection: input.SingleConnection,
                context: handoff.Request.Context, inspectionId: browserRequest.InspectionId,
                resolveFilenameFromResponse: input.AutomaticFilename && allowResponseName && browserRequest.SuggestedFilename is null).Task!;
        }

        void Acknowledge(Guid taskId)
        {
            if (handoff is not null)
            {
                coordinator.SetSourcePage(taskId, handoff.Request.SourcePage);
                handoff.Reply.TrySetResult(new(1, handoff.Request.RequestId, "accepted", taskId,
                    "Added to Syphon.", coordinator.Get(taskId).State.ToString()));
            }
        }

        var tasks = coordinator.GetTasks();
        var old = tasks.FirstOrDefault(task => string.Equals(task.Destination, destination, StringComparison.OrdinalIgnoreCase));
        if (Directory.Exists(destination))
            return Results.BadRequest(new { error = "A folder already uses that file name." });
        var duplicate = old is not null || File.Exists(destination);
        if (duplicate)
        {
            var canReplace = (old is null || old.State == DownloadState.Completed) && File.Exists(destination) &&
                !tasks.Any(task => string.Equals(task.ReplacementTarget, destination, StringComparison.OrdinalIgnoreCase));
            switch (input.DuplicateChoice)
            {
                case "existing":
                    if ((old is null || old.State == DownloadState.Completed) && !File.Exists(destination))
                        return Results.BadRequest(new { error = "The existing file is missing." });
                    if (handoff is not null)
                    {
                        if (old is null)
                            handoff.Reply.TrySetResult(new(1, handoff.Request.RequestId, "cancelled", null, "The existing file was kept."));
                        else
                        {
                            var browserRequest = handoff.Request;
                            coordinator.UseExistingBrowserDownload(browserRequest.RequestId, old.Id, url, browserRequest.Format,
                                browserRequest.VideoStream, browserRequest.AudioStream, browserRequest.YoutubeFormat, browserRequest.QualityHeight, browserRequest.Context);
                        }
                    }
                    if (input.Start && old is { RestartRequired: false, State: DownloadState.Paused or DownloadState.Failed or DownloadState.Cancelled })
                        coordinator.Resume(old.Id);
                    if (old is not null)
                        Acknowledge(old.Id);
                    return Results.Ok(new { id = old?.Id, duplicateResolved = true });
                case "replace" when canReplace:
                    var replacement = AddDownload(NumberedDestination(destination, tasks), allowResponseName: false);
                    await coordinator.PauseAsync(replacement.Id);
                    coordinator.ConfigureDuplicateReplacement(replacement.Id, destination, old?.Id);
                    if (input.Start)
                        coordinator.Resume(replacement.Id);
                    Acknowledge(replacement.Id);
                    return Results.Ok(new { replacement.Id, duplicateResolved = true });
                case "numbered":
                    destination = NumberedDestination(destination, tasks);
                    break;
                default:
                    // This is a decision for the UI, not a failed transport request. Qt 6.8's
                    // XMLHttpRequest discards HTTP 409 bodies, losing the duplicate choices.
                    return Results.Ok(new { duplicate = true, filename = Path.GetFileName(destination), canReplace });
            }
        }
        var task = AddDownload(destination);
        if (input.Start)
            coordinator.Resume(task.Id);
        Acknowledge(task.Id);
        return Results.Ok(new { task.Id, duplicateResolved = duplicate });
    }
    finally { submissions.Release(); }
});
app.MapPost("/tasks/{id:guid}/reveal", async Task<IResult> (Guid id) =>
{
    var task = coordinator.Get(id);
    if (task.State != DownloadState.Completed || task.ReplacementTarget is not null || !File.Exists(task.Destination))
        return Results.BadRequest(new { error = "The completed file is unavailable." });
    if (!OperatingSystem.IsWindows())
        return Results.BadRequest(new { error = "File selection is currently available on Windows." });
    try
    {
        var selected = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var shellThread = new Thread(() =>
        {
            try
            {
                Syphon.Desktop.DownloadLocation.SelectFile(task.Destination);
                selected.SetResult();
            }
            catch (Exception exception)
            {
                selected.SetException(exception);
            }
        }) { IsBackground = true };
        shellThread.SetApartmentState(ApartmentState.STA);
        shellThread.Start();
        await selected.Task;
        return Results.NoContent();
    }
    catch (System.ComponentModel.Win32Exception)
    {
        return Results.BadRequest(new { error = "Windows could not select the downloaded file." });
    }
});
app.MapPost("/tasks/{id:guid}/open-with", IResult (Guid id) =>
{
    var task = coordinator.Get(id);
    if (task.State != DownloadState.Completed || task.ReplacementTarget is not null || !File.Exists(task.Destination))
        return Results.BadRequest(new { error = "The completed file is unavailable." });
    if (!OperatingSystem.IsWindows())
        return Results.BadRequest(new { error = "The app chooser is currently available on Windows." });
    try
    {
        var startInfo = new ProcessStartInfo(Path.Combine(Environment.SystemDirectory, "rundll32.exe"))
        {
            UseShellExecute = false
        };
        startInfo.ArgumentList.Add("shell32.dll,OpenAs_RunDLL");
        startInfo.ArgumentList.Add(task.Destination);
        using var chooser = Process.Start(startInfo);
        return Results.NoContent();
    }
    catch (System.ComponentModel.Win32Exception ex) when (ex.NativeErrorCode == 1223)
    {
        return Results.NoContent();
    }
    catch (System.ComponentModel.Win32Exception)
    {
        return Results.BadRequest(new { error = "Windows could not open the app chooser." });
    }
});
StoredDownload[] ResolveTasks(Guid id)
{
    var members = coordinator.GetTasks().Where(task => task.SpotifyCollection?.Id == id || task.YoutubePlaylist?.Id == id).ToArray();
    return members.Length != 0 ? members : [coordinator.Get(id)];
}

app.MapGet("/tasks/{id:guid}/items", (Guid id) => new {
    items = ResolveTasks(id).Select(task => new {
        task.Id, title = task.SpotifyTrack?.Title ?? task.Filename, state = task.State.ToString(),
        task.Received, task.Total, task.EstimatedTotal, task.RestartRequired,
        message = DownloadRecovery.Describe(task)?.Summary ?? task.Message,
        recovery = DownloadRecovery.Describe(task)
    })
});
app.MapPost("/tasks/{id:guid}/retry-failed", (Guid id) => {
    var retried = 0;
    var blocked = new List<object>();
    foreach (var track in ResolveTasks(id).Where(track => track.State == DownloadState.Failed))
    {
        try { if (coordinator.RetryFailed(track.Id)) retried++; }
        catch (Exception error) when (error is InvalidOperationException or IOException or UnauthorizedAccessException)
        {
            var recovery = DownloadRecovery.Describe(track)!;
            blocked.Add(new { track.Id, title = track.SpotifyTrack?.Title ?? track.Filename,
                message = recovery.Action is "source" or "none" ? recovery.Summary + " " + recovery.NextStep
                    : track.RequiresBrowserContext ? "Open the original page and send it again with browser sign-in enabled in Syphon This."
                    : "This item could not restart. Check folder access and free space, then try again." });
        }
    }
    return Results.Ok(new { retried, blocked });
});

app.MapPost("/tasks/{id:guid}/pause", async (Guid id) =>
{
    var tracks = ResolveTasks(id);
    foreach (var track in tracks.Where(track => (track.SpotifyCollection is null && track.YoutubePlaylist is null) ||
        track.State is DownloadState.Queued or DownloadState.Starting or DownloadState.Downloading or DownloadState.RetryWaiting or DownloadState.Assembling))
        await coordinator.PauseAsync(track.Id);
    return Results.NoContent();
});
app.MapPost("/tasks/{id:guid}/cancel", async (Guid id) =>
{
    foreach (var track in ResolveTasks(id).Where(track => track.State is DownloadState.Queued or DownloadState.Starting
        or DownloadState.Downloading or DownloadState.RetryWaiting or DownloadState.Pausing or DownloadState.Assembling or DownloadState.Paused))
        await coordinator.PauseAsync(track.Id, cancel: true);
    return Results.NoContent();
});
app.MapPost("/tasks/{id:guid}/remove", async (Guid id, RemoveDownload input) =>
{
    foreach (var track in ResolveTasks(id))
        await coordinator.RemoveAsync(track.Id, input.DeletePartial);
    return Results.NoContent();
});
app.MapPost("/tasks/{id:guid}/restart", (Guid id) =>
{
    foreach (var track in ResolveTasks(id).Where(track => (track.SpotifyCollection is null && track.YoutubePlaylist is null) ||
        track.State is DownloadState.Paused or DownloadState.Failed or DownloadState.Cancelled))
        coordinator.Restart(track.Id);
    return Results.NoContent();
});
app.MapPost("/tasks/{id:guid}/resume", (Guid id) =>
{
    var tracks = ResolveTasks(id);
    var isCollection = tracks.Length > 1 || tracks[0].SpotifyCollection is not null || tracks[0].YoutubePlaylist is not null;
    foreach (var track in tracks.Where(track => !isCollection ||
        (track.State is DownloadState.Paused or DownloadState.Failed or DownloadState.Cancelled && !track.RestartRequired)))
        coordinator.Resume(track.Id);
    return Results.NoContent();
});
await app.StartAsync();
Console.WriteLine(app.Services.GetRequiredService<IServer>().Features.Get<IServerAddressesFeature>()!.Addresses.Single());
using var stopping = new CancellationTokenSource();
var replacements = PublishReplacements(stopping.Token);
var musicWorker = spotifyJobs.RunAsync(stopping.Token);
await Console.In.ReadLineAsync();
stopping.Cancel();
await Task.WhenAll(replacements, musicWorker);
await app.StopAsync();
return 0;

static Uri? OkVideoSource(Uri url)
{
    if (url.Scheme is not ("http" or "https") || !url.IsDefaultPort || url.UserInfo.Length != 0)
        return null;
    if (url.Host is "ok.ru" or "www.ok.ru" or "odnoklassniki.ru" or "www.odnoklassniki.ru")
        return PageVideoTools.IsKnownVideoPage(url) ? url : null;
    if (url.Host != "vptips.online" || url.AbsolutePath != "/ads3/temp/player.php")
        return null;
    var query = Microsoft.AspNetCore.WebUtilities.QueryHelpers.ParseQuery(url.Query);
    if (!query.TryGetValue("type", out var kind) || kind.Count != 1 || kind[0] != "ok" ||
        !query.TryGetValue("id", out var id) || id.Count != 1 || id[0] is not { Length: > 0 and <= 20 } value ||
        !value.All(char.IsAsciiDigit))
        return null;
    return new Uri("https://ok.ru/videoembed/" + value);
}

static string NumberedDestination(string destination, IEnumerable<StoredDownload> tasks)
{
    var folder = Path.GetDirectoryName(destination)!;
    var stem = Path.GetFileNameWithoutExtension(destination);
    var extension = Path.GetExtension(destination);
    var reserved = tasks.Select(task => task.Destination).ToHashSet(StringComparer.OrdinalIgnoreCase);
    for (var number = 2; ; number++)
    {
        var candidate = Path.Combine(folder, $"{stem} ({number}){extension}");
        if (!reserved.Contains(candidate) && !File.Exists(candidate) && !Directory.Exists(candidate))
            return candidate;
    }
}

async Task PublishReplacements(CancellationToken cancellationToken)
{
    const int maxAttempts = 10;
    var attempts = new Dictionary<Guid, int>();
    using var timer = new PeriodicTimer(TimeSpan.FromMilliseconds(500));
    try
    {
        while (await timer.WaitForNextTickAsync(cancellationToken))
        {
            var pending = coordinator.GetTasks()
                .Where(task => task.State == DownloadState.Completed && task.ReplacementTarget is not null)
                .ToArray();
            var pendingIds = pending.Select(task => task.Id).ToHashSet();
            foreach (var stale in attempts.Keys.Where(id => !pendingIds.Contains(id)).ToArray())
                attempts.Remove(stale);
            foreach (var task in pending)
            {
                var count = attempts.GetValueOrDefault(task.Id);
                if (count >= maxAttempts)
                    continue;
                try
                {
                    coordinator.FinalizeDuplicateReplacement(task.Id);
                    attempts.Remove(task.Id);
                }
                catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
                {
                    attempts[task.Id] = count + 1;
                    Console.Error.WriteLine(ex.Message);
                }
                catch (InvalidOperationException ex)
                {
                    attempts[task.Id] = maxAttempts;
                    Console.Error.WriteLine(ex.Message);
                }
            }
        }
    }
    catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested) { }
}

record NewDownload(string Url, string? Destination, bool Start, string? Folder, string? Filename, bool SingleConnection, string? DuplicateChoice, Guid? BrowserRequestId, Guid? MusicMatchId, bool AutomaticFilename = false);
record PlaylistLookup(string Url);
record PlaylistQueue(Guid Id, int[] Positions, string Folder, string Format, bool Start = false);
sealed record PlaylistDestination(string Root, string Folder, string Format, int[] Positions);
sealed record PlaylistReview(string Title, Dictionary<int, (Guid RequestId, YoutubeTools.PlaylistVideo Video)> Entries)
{
    public PlaylistDestination? Destination { get; set; }
    public HashSet<Guid> StartedTasks { get; } = [];
}
record MusicLookup(string Url, string? AlbumUrl);
record RemoveDownload(bool DeletePartial);


sealed record BrowserHandoff(BrowserRequest Request, string Filename)
{
    public DateTimeOffset ReceivedAt { get; } = DateTimeOffset.UtcNow;
    public TaskCompletionSource<BrowserReply> Reply { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);
}

record PreparedMusic(string Url, string? AlbumUrl, MusicMatch Match);
record QueueMusicCollection(string Url, string Folder, Guid[] MatchIds, bool Start);

record ReviewMusic(string Title, string VideoUrl, string? SourceUrl);
record ApproveMusic(Guid Id);

record NewSpotifyJob(Guid Id, string Url, string Folder, bool Start);
