using System.Text.Json;
using Syphon.Core;
using Syphon.Engine;

internal sealed class SpotifyJobs(string directory, DownloadCoordinator coordinator, SemaphoreSlim submissions)
{
    internal static Dictionary<string, int> Positions(IEnumerable<string> links) =>
        links.Select((url, index) => (url, position: index + 1))
            .DistinctBy(item => item.url).ToDictionary(item => item.url, item => item.position, StringComparer.Ordinal);

    internal static string Filename(MusicMatch match, int? position) =>
        DownloadCoordinator.SuggestedBrowserFilename(match.Video, "mp3",
            position is > 0 ? $"{position}. {match.Track.Title}" : match.Track.Title);

    internal sealed record Song(Guid Id, string Title, string Url, MusicMatch? Match = null, bool Checked = false);
    internal sealed record Job(Guid Id, string Url, string Folder, bool Start, MusicMatching.Album Album, Song[] Songs,
        string State = "Matching", string? Error = null);

    private readonly object fileGate = new();
    private readonly string root = Path.Combine(directory, "spotify-jobs");
    private string FileFor(Guid id) => Path.Combine(root, id.ToString("N") + ".json");

    internal Job? Read(Guid id)
    {
        lock (fileGate)
        {
            var path = FileFor(id);
            return File.Exists(path) ? JsonSerializer.Deserialize<Job>(File.ReadAllBytes(path)) : null;
        }
    }

    internal IEnumerable<Job> List()
    {
        var results = new List<Job>();
        lock (fileGate)
        {
            if (!Directory.Exists(root)) return results;
            foreach (var path in Directory.EnumerateFiles(root, "*.json"))
            {
                if (!Guid.TryParseExact(Path.GetFileNameWithoutExtension(path), "N", out var id)) continue;
                try
                {
                    if (Read(id) is { } job)
                        results.Add(job);
                }
                catch (Exception ex) when (ex is JsonException or IOException or UnauthorizedAccessException) { }
            }
        }
        return results;
    }

    internal void Save(Job job)
    {
        lock (fileGate)
        {
            Directory.CreateDirectory(root);
            var path = FileFor(job.Id);
            var scratch = path + ".tmp";
            using (var output = new FileStream(scratch, FileMode.Create, FileAccess.Write, FileShare.None))
            {
                JsonSerializer.Serialize(output, job);
                output.Flush(true);
            }
            File.Move(scratch, path, overwrite: true);
        }
    }

    internal async Task RunAsync(CancellationToken token)
    {
        try
        {
            using var timer = new PeriodicTimer(TimeSpan.FromSeconds(1));
            do
            {
                if (!Directory.Exists(root)) continue;
                foreach (var path in Directory.EnumerateFiles(root, "*.json"))
                {
                    token.ThrowIfCancellationRequested();
                    if (!Guid.TryParseExact(Path.GetFileNameWithoutExtension(path), "N", out var id)) continue;
                    Job? job = null;
                    try
                    {
                        job = Read(id);
                        if (job?.State == "Matching") await ProcessAsync(job, token);
                    }
                    catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or InvalidOperationException or ArgumentException or JsonException)
                    {
                        if (job is not null)
                            try { Save((Read(id) ?? job) with { State = "Failed", Error = ex.Message }); }
                            catch (IOException) { }
                            catch (UnauthorizedAccessException) { }
                    }
                }
            } while (await timer.WaitForNextTickAsync(token));
        }
        catch (OperationCanceledException) when (token.IsCancellationRequested) { }
    }

    private async Task ProcessAsync(Job job, CancellationToken token)
    {
        for (var index = 0; index < job.Songs.Length; index++)
        {
            token.ThrowIfCancellationRequested();
            var song = job.Songs[index];
            if (song.Checked) continue;
            var match = await MusicMatching.FindAlbumTrackAsync(job.Album, song.Url, token);
            job.Songs[index] = song with { Match = match, Checked = true };
            Save(job);
        }

        await submissions.WaitAsync(token);
        try
        {
            var group = new SpotifyCollection(job.Id, Path.GetFileName(job.Folder), job.Songs.Length,
                job.Songs.Where(song => song.Match is null).Select(song => song.Title).ToArray(), job.Url, Positions(job.Album.Tracks.Select(track => track.Url)));
            var accepted = new List<Guid>();
            foreach (var song in job.Songs)
            {
                if (song.Match is not { } match) continue;
                if (coordinator.BrowserStatus(song.Id) is { } existing)
                {
                    if (!existing.Removed) accepted.Add(existing.TaskId);
                    continue;
                }
                var track = match.Track;
                var filename = Filename(match, group.Positions?.GetValueOrDefault(song.Url));
                accepted.Add(coordinator.AcceptBrowserDownload(song.Id, match.Video, job.Folder, mediaFormat: "mp3",
                    filename: filename, startImmediately: false, spotifyTrack: track, spotifyCollection: group).TaskId);
            }
            if (job.Start)
                foreach (var id in accepted)
                    if (coordinator.Get(id).State == DownloadState.Paused) coordinator.Resume(id);
            Save(job with { State = accepted.Count == 0 ? "NeedsReview" : "Queued" });
        }
        finally { submissions.Release(); }
    }
}
