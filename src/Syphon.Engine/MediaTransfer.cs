using System.Diagnostics;
using System.Security.Cryptography;
using Syphon.Core;

namespace Syphon.Engine;

public sealed partial class DownloadCoordinator
{
    private readonly Dictionary<Guid, (string Url, long Stamp, MediaInfo Info)> mediaInspections = [];

    public void RememberMediaInspection(Guid inspectionId, Uri source, MediaInfo info)
    {
        lock (gate)
        {
            if (!mediaInspections.ContainsKey(inspectionId) && mediaInspections.Count >= 32)
                mediaInspections.Remove(mediaInspections.MinBy(entry => entry.Value.Stamp).Key);
            mediaInspections[inspectionId] = (PageVideoTools.CanonicalUrl(source).AbsoluteUri, Stopwatch.GetTimestamp(), info);
        }
    }

    private MediaInfo? PreparedMedia(StoredDownload task)
    {
        lock (gate)
        {
            if (task.MediaInspectionId is not Guid key || !mediaInspections.TryGetValue(key, out var entry) ||
                Stopwatch.GetElapsedTime(entry.Stamp) >= TimeSpan.FromMinutes(2) ||
                entry.Url != PageVideoTools.CanonicalUrl(new Uri(task.Url)).AbsoluteUri)
                return null;
            return entry.Info;
        }
    }

    private static MediaChoice? PreparedChoice(StoredDownload task, MediaInfo info) =>
        task.MediaFormat != "mp4" ? info.Qualities.FirstOrDefault(q => q.AudioStream == task.AudioStream) :
        task.YoutubeFormat is string format ? info.Qualities.FirstOrDefault(q => q.YoutubeFormat == format) :
        task.QualityHeight is int height ? info.Qualities.FirstOrDefault(q => MediaTools.DisplayTier(q.Height) == height) :
        task.VideoStream is int stream ? info.Qualities.FirstOrDefault(q => q.VideoStream == stream && q.AudioStream == task.AudioStream) :
        info.Qualities.FirstOrDefault();

    private async Task TransferMediaAsync(Guid id, CancellationToken token)
    {
        var task = Get(id);
        var audioOnly = task.MediaFormat != "mp4" && !MediaTools.IsCaptionFormat(task.MediaFormat);
        var extractor = PageVideoTools.RequiresExtractor(task) || RequestContext(id) is not null;
        var prepared = PreparedMedia(task);
        var choice = prepared is null ? null : PreparedChoice(task, prepared);
        if ((!audioOnly || prepared?.HasAudio != true) && choice is null || choice?.ResolveAtDownload == true)
            prepared = null;
        File.Delete(task.PartPath); // Only this task's owned scratch path. Media always restarts before a final digest exists.
        Update(id, t => t with { State = DownloadState.Downloading, Received = 0, Committed = 0, Total = null, EstimatedTotal = null, SizeEstimateSource = null, MediaDurationSeconds = null, Blocks = [],
            Connections = 0, BytesPerSecond = 0, Message = prepared is not null ? "Starting media transfer…" :
                task.MediaInspectionId is not null ? "Refreshing source…" : "Checking source…" });
        if (prepared is not null)
        {
            SetMediaDuration(id, prepared.Duration);
            SetSizeEstimate(id, audioOnly ? MediaTools.EstimateAudioBytes(task.MediaFormat!, prepared.Duration, extractor) : choice?.EstimatedBytes, "Selected video and audio metadata; final container size may differ.");
        }
        IReadOnlyDictionary<string, string>? tags = prepared?.Tags;
        var progressGate = new object();
        long received = 0, previous = 0, lastChange = Stopwatch.GetTimestamp();
        long processedBytes = 0; double processedSeconds = 0, lastEstimatedSeconds = 0;
        Stopwatch? clock = null;
        var phase = Get(id).Message.TrimEnd('…');
        void SetPhase(string value)
        {
            lock (progressGate) phase = value;
        }
        void Progress(long bytes)
        {
            if (bytes < 0) return;
            lock (progressGate)
            {
                // yt-dlp restarts its byte counter when it switches from video to audio.
                var delta = bytes >= previous ? bytes - previous : bytes;
                previous = bytes;
                if (delta == 0) return;
                received += Math.Min(delta, long.MaxValue - received);
                clock ??= Stopwatch.StartNew(); lastChange = Stopwatch.GetTimestamp();
            }
        }
        using var reporting = CancellationTokenSource.CreateLinkedTokenSource(token);
        async Task ReportProgress()
        {
            using var timer = new PeriodicTimer(TimeSpan.FromMilliseconds(250));
            while (await timer.WaitForNextTickAsync(reporting.Token).ConfigureAwait(false))
            {
                long count; double rate; string stage;
                lock (progressGate)
                {
                    count = received;
                    stage = phase;
                    rate = stage == "Finishing output" || clock is null || Stopwatch.GetElapsedTime(lastChange).TotalSeconds >= 2 ? 0
                        : count / Math.Max(.25, clock.Elapsed.TotalSeconds);
                }
                Update(id, t => t with { Received = count, BytesPerSecond = rate,
                    Message = (stage is "Checking source" or "Refreshing source" or "Starting media transfer" && count > 0 ? "Downloading media" : stage) + "…" }, persist: false);
                long sampleBytes; double sampleSeconds;
                lock (progressGate) { sampleBytes = processedBytes; sampleSeconds = processedSeconds; }
                if (sampleSeconds >= lastEstimatedSeconds + 5) {
                    var estimateBytes = EstimateFromPlayback(Get(id).MediaDurationSeconds, sampleBytes, sampleSeconds);
                    if (estimateBytes is not null) { SetSizeEstimate(id, estimateBytes, "Full video duration × observed output bytes per second of video playback. Variable bitrate and final container overhead may differ."); lastEstimatedSeconds = sampleSeconds; }
                }
            }
        }
        var reporter = ReportProgress();
        var estimate = prepared is null && task.MediaInspectionId is null && !PageVideoTools.RequiresExtractor(task) && (task.VideoStream is not null || task.MediaFormat == "mp3")
            ? EstimateSelectedMediaAsync(task, reporting.Token) : Task.CompletedTask;
        try
        {
            if (extractor)
                await YoutubeTools.DownloadAsync(task, Progress, token, info => {
                    tags = info.Tags;
                    if (options.DiskSpaceProtectionEnabled && info.Qualities.FirstOrDefault(q => q.YoutubeFormat == task.YoutubeFormat)?.EstimatedBytes is long estimateBytes) DownloadSafety.EnsureSpace(task.PartPath, checked(estimateBytes * 3));
                    ApplyVideoTitle(id, info.Title);
                    SetMediaDuration(id, info.Duration);
                    if (audioOnly) SetSizeEstimate(id, MediaTools.EstimateAudioBytes(task.MediaFormat!, info.Duration, true), "Duration and target audio bitrate.");
                    if (task.MediaFormat == "mp4" && task.YoutubeFormat is not null)
                        SetSizeEstimate(id, info.Qualities.FirstOrDefault(q => q.YoutubeFormat == task.YoutubeFormat)?.EstimatedBytes,
                            "Selected video and audio metadata; final container size may differ.");
                }, SetPhase, prepared, RequestContext(id)).ConfigureAwait(false);
            else
            {
                if (prepared is null && task.MediaInspectionId is not null)
                {
                    var refreshed = await MediaTools.InspectAsync(new(task.Url), token, boundedProbe: true, fast: false).ConfigureAwait(false);
                    choice = PreparedChoice(task, refreshed);
                    if (audioOnly ? !refreshed.HasAudio : choice is null)
                        throw new IOException("The selected stream is no longer available. Open the media menu and choose again.");
                    prepared = refreshed;
                    SetMediaDuration(id, prepared.Duration);
                    SetSizeEstimate(id, audioOnly ? MediaTools.EstimateAudioBytes(task.MediaFormat!, refreshed.Duration, false) : choice?.EstimatedBytes, "Refreshed video and audio metadata; final container size may differ.");
                    tags = prepared.Tags;
                }
                var selected = prepared is not null && choice is not null
                    ? task with { VideoStream = choice.VideoStream, AudioStream = choice.AudioStream } : task;
                await MediaTools.ConvertAsync(selected, Progress, token,
                bytes => SetSizeEstimate(id, bytes, "Duration and selected stream bitrates; final container size may differ."),
                (bytes, seconds) => { lock (progressGate) { if (seconds >= processedSeconds && bytes >= processedBytes) { processedBytes = bytes; processedSeconds = seconds; } } },
                info => { tags = info.Tags; SetMediaDuration(id, info.Duration); }).ConfigureAwait(false);
            }
        }
        finally
        {
            reporting.Cancel();
            await estimate.ConfigureAwait(false);
            try { await reporter.ConfigureAwait(false); } catch (OperationCanceledException) when (reporting.IsCancellationRequested) { }
            Update(id, t => t with { BytesPerSecond = 0 }, persist: false);
        }
        token.ThrowIfCancellationRequested();
        Update(id, t => t with { Message = "Verifying finished " + task.MediaFormat!.ToUpperInvariant() + "…" }, persist: false);
        if (task.SpotifyTrack is { } track) await MusicMatching.EmbedArtworkAsync(task.PartPath, track, token);
        else if (task.MediaFormat == "mp3" && options.MediaMetadataEnabled) await MediaTags.ApplyAsync(task.PartPath, tags, token).ConfigureAwait(false);
        await using var file = new FileStream(task.PartPath, FileMode.Open, FileAccess.ReadWrite, FileShare.None, 1024 * 1024, FileOptions.Asynchronous);
        if (file.Length == 0) throw new IOException("Media processing produced an empty file.");
        // File durability precedes metadata. Final media output uses the same verified publication journal as HTTP tasks.
        file.Flush(true);
        var blocks = new List<CheckpointBlock>(); var buffer = new byte[1024 * 1024]; long offset = 0;
        using var whole = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
        while (offset < file.Length)
        {
            var length = (int)Math.Min(buffer.Length, file.Length - offset);
            await file.ReadExactlyAsync(buffer.AsMemory(0, length), token).ConfigureAwait(false);
            whole.AppendData(buffer, 0, length);
            blocks.Add(new(offset, length, Convert.ToHexStringLower(SHA256.HashData(buffer.AsSpan(0, length))))); offset += length;
        }
        Update(id, t => t with { Committed = offset, Received = offset, Total = offset, EstimatedTotal = null, SizeEstimateSource = null, Blocks = blocks.ToArray(), BytesPerSecond = 0,
            Sha256 = Convert.ToHexStringLower(whole.GetHashAndReset()), Message = "Media processing complete. Verifying output…" });
    }

    private void ApplyVideoTitle(Guid id, string? title)
    {
        if (string.IsNullOrWhiteSpace(title)) return;
        lock (gate)
        {
            var task = tasks[id];
            // Only replace an automatically generated browser name. Explicit destinations stay authoritative.
            var placeholder = PageVideoTools.PlaceholderStem(new(task.Url)) + (task.YoutubeFormat is null ? "" : "-" + task.YoutubeFormat) + "." + task.MediaFormat;
            var currentStem = Path.GetFileNameWithoutExtension(task.Filename);
            var placeholderStem = Path.GetFileNameWithoutExtension(placeholder);
            var isPlaceholder = task.Filename == placeholder || currentStem.StartsWith(placeholderStem + " (", StringComparison.Ordinal)
                && currentStem.EndsWith(')') && int.TryParse(currentStem.AsSpan(placeholderStem.Length + 2, currentStem.Length - placeholderStem.Length - 3), out var suffix) && suffix >= 2;
            if (task.BrowserRequestId is null || task.PreserveFilename || !isPlaceholder) return;
            var stem = SafeFilename(title); var extension = "." + task.MediaFormat;
            var folder = Path.GetDirectoryName(task.Destination)!;
            var destination = Path.Combine(folder, stem + extension); var number = 2;
            while (File.Exists(destination) || Directory.Exists(destination) || tasks.Values.Any(t => t.Id != id && string.Equals(t.Destination, destination, StringComparison.OrdinalIgnoreCase)))
            {
                if (number > 10000) throw new IOException("Too many files have that name. Choose a destination in Syphon.");
                destination = Path.Combine(folder, $"{stem} ({number++}){extension}");
            }
            Set(task with { Destination = destination });
        }
    }
}
