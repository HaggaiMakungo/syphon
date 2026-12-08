using System.Text.Json;
using System.Text.RegularExpressions;

namespace Syphon.Engine;

public static partial class YoutubeTools
{
    public const string Playlist1080Format = "syphon-max-1080";
    public sealed record PlaylistVideo(int Position, string Title, string? VideoId, double? Duration);
    public sealed record Playlist(string Title, PlaylistVideo[] Videos);
    public sealed record MusicSearchCandidate(string Title, string Channel, Uri Url, double? DurationSeconds);

    [GeneratedRegex("^[A-Za-z0-9_-]{2,128}$")] private static partial Regex PlaylistIdPattern();

    public static async Task<Playlist> InspectPlaylistAsync(Uri url, CancellationToken token = default)
    {
        HttpDownloadEngine.ValidateUrl(url);
        if (!url.IsDefaultPort || url.Host is not ("youtube.com" or "www.youtube.com" or "m.youtube.com" or "music.youtube.com") ||
            url.AbsolutePath != "/playlist")
            throw new ArgumentException("Enter a YouTube playlist link.");
        var ids = url.Query.TrimStart('?').Split('&').Select(part => part.Split('=', 2))
            .Where(part => part.Length == 2 && part[0] == "list").Select(part => part[1]).ToArray();
        if (ids.Length != 1 || !PlaylistIdPattern().IsMatch(ids[0]))
            throw new ArgumentException("Enter a YouTube playlist link with a valid playlist ID.");

        var args = CommonArguments().ToList();
        args.Remove("--no-playlist");
        args[args.IndexOf("--use-extractors") + 1] = "youtube:tab,youtube";
        args.AddRange(["--yes-playlist", "--flat-playlist", "--dump-single-json",
            "--", "https://www.youtube.com/playlist?list=" + ids[0]]);
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
        timeout.CancelAfter(TimeSpan.FromSeconds(60));
        try
        {
            using var document = JsonDocument.Parse(await RunAsync(args, null, timeout.Token));
            var root = document.RootElement;
            if (!root.TryGetProperty("entries", out var entries) || entries.ValueKind != JsonValueKind.Array)
                throw new IOException("YouTube did not return playlist entries.");
            var videos = entries.EnumerateArray().Select((entry, index) =>
            {
                var title = Text(entry, "title");
                var id = Text(entry, "id");
                var unavailable = !IdPattern().IsMatch(id) || Text(entry, "availability") is "private" or "premium_only" or "subscriber_only" or "needs_auth"
                    || title is "[Private video]" or "[Deleted video]";
                double? duration = entry.ValueKind == JsonValueKind.Object && entry.TryGetProperty("duration", out var length)
                    && length.ValueKind == JsonValueKind.Number && length.TryGetDouble(out var seconds) && double.IsFinite(seconds) && seconds > 0
                    ? seconds : null;
                return new PlaylistVideo(index + 1, title.Length == 0 ? "Unavailable video" : title[..Math.Min(title.Length, 500)],
                    unavailable ? null : id, duration);
            }).ToArray();
            var name = Text(root, "title");
            return new(name.Length == 0 ? "YouTube playlist" : name[..Math.Min(name.Length, 500)], videos);
        }
        catch (OperationCanceledException) when (!token.IsCancellationRequested) { throw new IOException("Playlist discovery timed out."); }
        catch (JsonException error) { throw new IOException("YouTube did not return a readable playlist.", error); }

        static string Text(JsonElement entry, string key) => entry.ValueKind == JsonValueKind.Object
            && entry.TryGetProperty(key, out var value) && value.ValueKind == JsonValueKind.String ? value.GetString() ?? "" : "";
    }
    internal static Func<string[], Action<long>?, CancellationToken, Task<string>>? TestRunner { get; set; }
    private static Task<string> RunAsync(IEnumerable<string> args, Action<long>? progress, CancellationToken token) =>
        TestRunner is { } test ? test(args.ToArray(), progress, token) : MediaTools.RunAsync("yt-dlp", args, progress, token);
    public static bool IsYoutubeHost(Uri url) => url.Host.ToLowerInvariant() is "youtube.com" or "www.youtube.com" or "m.youtube.com" or "music.youtube.com" or "youtu.be" or "www.youtu.be" or "www.youtube-nocookie.com" or "youtube-nocookie.com";
    public static bool IsCaptionUrl(Uri url) => url.Scheme == "https" && url.IsDefaultPort && string.IsNullOrEmpty(url.UserInfo) &&
        url.Host is "youtube.com" or "www.youtube.com" && url.AbsolutePath == "/api/timedtext";
    public static bool IsYoutubeVideoTarget(Uri url) => IsYoutubeHost(url) && !IsCaptionUrl(url);
    [GeneratedRegex("^[A-Za-z0-9_-]{11}$")] private static partial Regex IdPattern();
    [GeneratedRegex("^[A-Za-z0-9][A-Za-z0-9_.-]{0,63}$")] private static partial Regex FormatPattern();
    public static bool ValidFormat(string value) => FormatPattern().IsMatch(value);
    [GeneratedRegex(@"(?<!\d)(144|240|360|480|720|1080|1440|2160|4320)p", RegexOptions.IgnoreCase)] private static partial Regex QualityPattern();
    internal static int QualityHeight(string note, int height)
    {
        var match = QualityPattern().Match(note);
        if (match.Success) return int.Parse(match.Groups[1].Value, System.Globalization.CultureInfo.InvariantCulture);
        // Cropped uploads can have heights such as 1920 for YouTube's 2160p tier.
        // The platform label takes precedence; absent that, use only height, never width.
        return new[] { 144, 240, 360, 480, 720, 1080, 1440, 2160, 4320 }.MinBy(tier => Math.Abs((long)tier - height));
    }
    public static string VideoId(Uri url)
    {
        HttpDownloadEngine.ValidateUrl(url);
        if (!IsYoutubeHost(url) || !url.IsDefaultPort) throw new ArgumentException("Choose a YouTube video link.");
        var parts = url.AbsolutePath.Trim('/').Split('/'); string? id = null;
        if (url.Host is "youtu.be" or "www.youtu.be" && parts.Length == 1) id = parts[0];
        else if (parts.Length == 2 && parts[0] is "shorts" or "embed" or "live") id = parts[1];
        else if (url.AbsolutePath == "/watch")
        {
            var ids = url.Query.TrimStart('?').Split('&').Select(p => p.Split('=', 2)).Where(p => p.Length == 2 && p[0] == "v").Select(p => Uri.UnescapeDataString(p[1])).Distinct().ToArray();
            if (ids.Length == 1) id = ids[0];
        }
        if (id is null || !IdPattern().IsMatch(id)) throw new ArgumentException("Choose an individual YouTube video, Shorts or embed link. Playlists and channels are not supported.");
        return id;
    }
    public static Uri CanonicalUrl(Uri url) => new("https://www.youtube.com/watch?v=" + VideoId(url));

    internal static string[] CommonArguments() => ["--ignore-config", "--no-config-locations", "--no-plugin-dirs", "--no-remote-components",
        "--no-js-runtimes", "--js-runtimes", "node:" + MediaTools.FindTool("node"), "--no-cache-dir", "--no-playlist", "--use-extractors", "youtube",
        "--socket-timeout", "10", "--retries", "3", "--extractor-retries", "3", "--fragment-retries", "3", "--no-warnings", "--color", "never"];

    private static string[] ArgumentsFor(Uri url){
        var args=CommonArguments().ToList();
        if(!IsYoutubeVideoTarget(url)){var index=args.IndexOf("--use-extractors");args.RemoveRange(index,2);}
        return args.ToArray();
    }

    internal static async Task<MusicMatch?> MatchMusicAsync(SpotifyTrack track, CancellationToken token)
    {
        var artist = track.PrimaryArtist ?? track.Artist;
        var first = await SearchAsync(artist + " " + track.Title, 12, token);
        var match = MusicMatching.Pick(track, first);
        if (match is not null && MusicMatching.UploadPreference(match.VideoTitle) == 0) return match;

        var candidates = first.ToList();
        foreach (var query in MusicMatching.RecoveryQueries(track))
        {
            candidates.AddRange(await SearchAsync(query, 15, token));
            match = MusicMatching.Pick(track, candidates);
            if (match is not null && MusicMatching.UploadPreference(match.VideoTitle) == 0) return match;
        }

        foreach (var candidate in MusicMatching.NearMatches(track, candidates)
            .Where(item => match is null || MusicMatching.UploadPreference(item.VideoTitle) < MusicMatching.UploadPreference(match.VideoTitle))
            .DistinctBy(item => item.Video).Take(3))
        {
            try
            {
                var info = await InspectAsync(candidate.Video, token);
                if (info.Duration is double seconds && Math.Abs(seconds - track.DurationMs / 1000d) <= MusicMatching.DurationToleranceSeconds)
                    return candidate with { VideoSeconds = seconds };
            }
            catch (IOException) { /* An unavailable candidate does not rule out the others. */ }
        }
        return match;
    }

    private static async Task<JsonElement[]> SearchAsync(string query, int count, CancellationToken token)
    {
        var args = CommonArguments().ToList();
        args[args.IndexOf("--use-extractors") + 1] = "youtube:search,youtube";
        args.AddRange(["--flat-playlist", "--dump-single-json", "--", $"ytsearch{count}:{query}"]);
        using var result = JsonDocument.Parse(await RunAsync(args, null, token).ConfigureAwait(false));
        return result.RootElement.TryGetProperty("entries", out var entries) && entries.ValueKind == JsonValueKind.Array
            ? entries.EnumerateArray().Select(entry => entry.Clone()).ToArray() : [];
    }

    public static async Task<MusicSearchCandidate[]> SearchMusicCandidatesAsync(string query, int count = 5, CancellationToken token = default)
    {
        if (string.IsNullOrWhiteSpace(query))
            return [];

        if (TestRunner is null)
        {
            MediaTools.FindTool("yt-dlp");
            MediaTools.FindTool("node");
        }

        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
        timeout.CancelAfter(TimeSpan.FromSeconds(25));
        try
        {
            var entries = await SearchAsync(query.Trim(), Math.Clamp(count, 1, 15), timeout.Token).ConfigureAwait(false);
            var list = new List<MusicSearchCandidate>(entries.Length);
            foreach (var entry in entries)
            {
                var id = Text(entry, "id");
                if (!IdPattern().IsMatch(id))
                    continue;

                var title = Text(entry, "title");
                var channel = Text(entry, "channel");
                if (channel.Length == 0)
                    channel = Text(entry, "uploader");

                double? duration = entry.ValueKind == JsonValueKind.Object &&
                    entry.TryGetProperty("duration", out var d) &&
                    d.ValueKind == JsonValueKind.Number &&
                    d.TryGetDouble(out var seconds) &&
                    double.IsFinite(seconds) &&
                    seconds > 0
                    ? seconds
                    : null;

                list.Add(new MusicSearchCandidate(
                    title.Length == 0 ? "YouTube video" : title[..Math.Min(title.Length, 300)],
                    channel.Length == 0 ? "YouTube" : channel[..Math.Min(channel.Length, 160)],
                    new Uri("https://www.youtube.com/watch?v=" + id),
                    duration));
            }
            return list.ToArray();
        }
        catch (OperationCanceledException) when (!token.IsCancellationRequested)
        {
            throw new IOException("YouTube search timed out. Try again.");
        }
        catch (JsonException ex)
        {
            throw new IOException("YouTube search results could not be read.", ex);
        }

        static string Text(JsonElement entry, string key) =>
            entry.ValueKind == JsonValueKind.Object &&
            entry.TryGetProperty(key, out var value) &&
            value.ValueKind == JsonValueKind.String
                ? value.GetString() ?? ""
                : "";
    }

    private static readonly System.Collections.Concurrent.ConcurrentDictionary<string, (long Stamp, MediaInfo Info)> inspectionCache = new(StringComparer.Ordinal);

    public static async Task<MediaInfo> InspectAsync(Uri url, CancellationToken token = default)
    {
        var canonical = PageVideoTools.CanonicalUrl(url);
        if (TestRunner is null && inspectionCache.TryGetValue(canonical.AbsoluteUri, out var cached) &&
            System.Diagnostics.Stopwatch.GetElapsedTime(cached.Stamp) < TimeSpan.FromSeconds(60))
            return cached.Info;
        if (TestRunner is null) { MediaTools.FindTool("yt-dlp"); MediaTools.FindTool("node"); }
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token); timeout.CancelAfter(TimeSpan.FromSeconds(35));
        string json;
        try
        {
            var args = ArgumentsFor(canonical).Concat(new[] { "--skip-download", "--print", "%(.{id,title,artist,album,track_number,release_year,live_status,is_live,duration,availability,has_drm,formats})j", "--", canonical.AbsoluteUri });
            json = await RunAsync(args, null, timeout.Token).ConfigureAwait(false);
        }
        catch (OperationCanceledException) when (!token.IsCancellationRequested) { throw new IOException("Video inspection timed out. Try again later or update the video extractor."); }
        try
        {
            var info = ParseInfo(json, IsYoutubeVideoTarget(canonical));
            if (TestRunner is null)
            {
                if (inspectionCache.Count >= 64) inspectionCache.Clear();
                inspectionCache[canonical.AbsoluteUri] = (System.Diagnostics.Stopwatch.GetTimestamp(), info);
            }
            return info;
        }
        catch(JsonException ex){throw new IOException("This page did not resolve to a single video. Use an individual video link.",ex);}
    }

    internal static MediaInfo ParseInfo(string json,bool youtube=true)
    {
        using var document = JsonDocument.Parse(json); var root = document.RootElement;
        var site=youtube?"YouTube":"Video page";
        if(root.TryGetProperty("has_drm",out var protectedMedia)&&protectedMedia.ValueKind==JsonValueKind.True)throw new IOException("This video is encrypted or protected and cannot be downloaded.");
        string Text(JsonElement e, string key) => e.TryGetProperty(key, out var value) && value.ValueKind == JsonValueKind.String ? value.GetString() ?? "" : "";
        int Number(JsonElement e, string key) => e.TryGetProperty(key, out var value) && value.ValueKind == JsonValueKind.Number && value.TryGetInt32(out var n) ? n : 0;
        double? duration = root.TryGetProperty("duration", out var d) && d.ValueKind == JsonValueKind.Number && d.TryGetDouble(out var seconds) && double.IsFinite(seconds) && seconds > 0 ? seconds : null;
        long? Size(JsonElement format) {
            foreach (var key in new[] { "filesize", "filesize_approx" })
                if (format.TryGetProperty(key, out var value) && value.ValueKind == JsonValueKind.Number && value.TryGetInt64(out var size) && size > 0) return size;
            return format.TryGetProperty("tbr", out var rate) && rate.ValueKind == JsonValueKind.Number && rate.TryGetDouble(out var kbps)
                ? MediaTools.EstimateBytes(duration, kbps * 1000) : null;
        }
        if (root.TryGetProperty("is_live",out var live)&&live.ValueKind==JsonValueKind.True||Text(root, "live_status") is "is_live" or "is_upcoming" or "post_live") throw new IOException(site+" live/upcoming videos are not supported. Choose an available on-demand video.");
        if (Text(root, "availability") is "private" or "premium_only" or "subscriber_only" or "needs_auth") throw new IOException("This video requires an account or subscription. Syphon does not import video login sessions.");
        if (!root.TryGetProperty("formats", out var formats) || formats.ValueKind != JsonValueKind.Array) throw new IOException(site+" returned no downloadable formats. Choose an individual video link.");
        var audioFormats = formats.EnumerateArray().Where(f => !(f.TryGetProperty("has_drm", out var drm) && drm.ValueKind == JsonValueKind.True)
            && ValidFormat(Text(f, "format_id")) && Text(f, "vcodec") == "none" && Text(f, "acodec") is not ("" or "none"))
            .OrderByDescending(f => Text(f, "ext") == "m4a").ThenByDescending(f => Size(f) ?? 0).ToArray();
        var audioSize = audioFormats.Length > 0 ? Size(audioFormats[0]) : null;
        var choices = new List<MediaChoice>(); bool audio = false;
        foreach (var format in formats.EnumerateArray())
        {
            if (format.TryGetProperty("has_drm", out var drm) && drm.ValueKind == JsonValueKind.True) continue;
            var id = Text(format, "format_id"); if (!ValidFormat(id)) continue;
            var acodec = Text(format, "acodec"); if (acodec.Length > 0 && acodec != "none") audio = true;
            var codec = Text(format, "vcodec"); var height = Number(format, "height");
            if (codec.Length == 0 || codec is "none" or "images" || Text(format,"ext") is "mhtml" or "jpg" or "jpeg" or "png" or "webp" || height <= 0) continue;
            long? bitrate = format.TryGetProperty("tbr", out var b) && b.ValueKind == JsonValueKind.Number && b.TryGetDouble(out var rate) && double.IsFinite(rate) && rate is > 0 and < 1000000 ? (long)(rate * 1000) : null;
            var size = Size(format);
            if (acodec is "" or "none") size = size is long videoBytes && audioSize is long audioBytes && videoBytes <= long.MaxValue - audioBytes ? videoBytes + audioBytes : null;
            var width=Number(format,"width");var displayHeight=!youtube&&width>0&&width<height?width:height;
            choices.Add(new(0, null, width, height, codec.Length > 40 ? codec[..40] : codec, bitrate, id, QualityHeight(Text(format, "format_note"), displayHeight), size));
        }
        var availableVideoFormats = choices.Select(c => c.YoutubeFormat!).Distinct(StringComparer.Ordinal).ToArray();
        choices = choices.GroupBy(c => (c.QualityHeight, c.Codec)).Select(g => g.OrderByDescending(c => c.Bitrate).First())
            .OrderByDescending(c => c.QualityHeight).ThenByDescending(c => c.Bitrate).Take(32).ToList();
        if(choices.Count==0&&!youtube){
            var eligible=formats.EnumerateArray().Where(f=>!(f.TryGetProperty("has_drm",out var drm)&&drm.ValueKind==JsonValueKind.True)&&Text(f,"vcodec") is not ("none" or "images")&&Text(f,"ext") is not ("mhtml" or "jpg" or "jpeg" or "png" or "webp")).FirstOrDefault();
            if(eligible.ValueKind==JsonValueKind.Object)choices.Add(new(0,null,0,0,"unknown",null,ValidFormat(Text(eligible,"format_id"))?Text(eligible,"format_id"):null));
        }
        if(choices.Count==0&&formats.EnumerateArray().Any(f=>f.TryGetProperty("has_drm",out var drm)&&drm.ValueKind==JsonValueKind.True))throw new IOException("This video is encrypted or protected and cannot be downloaded.");
        if (choices.Count == 0) throw new IOException("No unprotected "+(youtube?"YouTube ":"")+"video formats were available.");
        var title = Text(root, "title");
        return new(choices.ToArray(), audio, duration, site+" qualities detected. Choose a quality or extract audio.", title.Length > 512 ? title[..512] : title, Tags: MediaTags.FromJson(root))
        { AvailableVideoFormats = availableVideoFormats };
    }

    internal static string FormatSelector(string? selected, string output)
    {
        if (output != "mp4") return "bestaudio/best";
        if (selected == Playlist1080Format)
            return "bestvideo[height<=1080][ext=mp4]+bestaudio[ext=m4a]/best[height<=1080][ext=mp4]/bestvideo[height<=1080]+bestaudio/best[height<=1080]";
        if (selected is null) return "bestvideo[ext=mp4]+bestaudio[ext=m4a]/best[ext=mp4]/bestvideo+bestaudio/best";
        if (!ValidFormat(selected)) throw new ArgumentException("Invalid YouTube format.");
        return $"{selected}[acodec=none]+bestaudio[ext=m4a]/{selected}[acodec=none]+bestaudio/{selected}";
    }
    internal static bool RetainPartial(StoredDownload task) => true;

    internal static string OutputTemplate(StoredDownload task) => (task.PartPath + ".yt.").Replace("%", "%%") + "%(ext)s";

    private static IEnumerable<string> ContextArguments(Uri canonical, Syphon.Core.DownloadRequestContext? context, MediaCookieSession? session)
    {
        if (context is null) yield break;
        if (session is not null)
        {
            yield return "--cookies";
            yield return session.Path;
        }
        if (!string.IsNullOrWhiteSpace(context.UserAgent))
        {
            yield return "--user-agent";
            yield return context.UserAgent;
        }
        if (!string.IsNullOrWhiteSpace(context.Referrer))
        {
            yield return "--referer";
            // The extractor may use this header on CDN requests; do not forward page tokens.
            yield return new Uri(context.Referrer).GetLeftPart(UriPartial.Authority) + "/";
        }
    }

    public static async Task<MediaInfo> InspectWithContextAsync(Uri canonical, Syphon.Core.DownloadRequestContext context, CancellationToken token)
    {
        using var session = new MediaCookieSession(context);
        if (TestRunner is null) { MediaTools.FindTool("yt-dlp"); MediaTools.FindTool("node"); }
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token); timeout.CancelAfter(TimeSpan.FromSeconds(35));
        string json;
        try
        {
            var args = ArgumentsFor(canonical).Concat(ContextArguments(canonical, context, session))
                .Concat(new[] { "--skip-download", "--print", "%(.{id,title,artist,album,track_number,release_year,live_status,is_live,duration,availability,has_drm,formats})j", "--", canonical.AbsoluteUri });
            json = await RunAsync(args, null, timeout.Token).ConfigureAwait(false);
        }
        catch (OperationCanceledException) when (!token.IsCancellationRequested) { throw new IOException("Video inspection timed out. Try again later or update the video extractor."); }
        try { return ParseInfo(json, IsYoutubeVideoTarget(canonical)); }
        catch (JsonException ex) { throw new IOException("This page did not resolve to a single video. Use an individual video link.", ex); }
    }

    internal static async Task DownloadAsync(StoredDownload task, Action<long> progress, CancellationToken token, Action<MediaInfo>? inspected = null, Action<string>? phase = null, MediaInfo? prepared = null, Syphon.Core.DownloadRequestContext? context = null)
    {
        using var session = context is null ? null : new MediaCookieSession(context);
        var canonical = PageVideoTools.CanonicalUrl(new(task.Url));
        var info = context is null ? prepared ?? await InspectAsync(canonical, token).ConfigureAwait(false) : await InspectWithContextAsync(canonical, context, token).ConfigureAwait(false);
        if (!task.ApprovedSpotifyVersion && task.SpotifyTrack is { } track &&
            (info.Duration is not double seconds || Math.Abs(seconds - track.DurationMs / 1000d) > MusicMatching.DurationToleranceSeconds))
            throw new IOException("The matched video's duration changed. Find the Spotify track match again.");
        if (task.YoutubeFormat is not (null or Playlist1080Format) &&
            info.AvailableVideoFormats?.Contains(task.YoutubeFormat, StringComparer.Ordinal) != true &&
            !info.Qualities.Any(q => q.YoutubeFormat == task.YoutubeFormat))
            throw new IOException("That video quality is no longer available. Refresh the video menu and choose again.");
        token.ThrowIfCancellationRequested();
        inspected?.Invoke(info);
        var prefix = task.PartPath + ".yt.";
        var resumable = RetainPartial(task);
        var completed = false;
        if (!resumable) Cleanup(task);
        try
        {
            var args = ArgumentsFor(canonical).Concat(ContextArguments(canonical, context, session)).Concat(new[] { "--no-overwrites", resumable ? "--continue" : "--no-continue", resumable ? "--part" : "--no-part", "--concurrent-fragments", "4", "--no-keep-fragments", "--abort-on-unavailable-fragments", "--progress", "--newline", "--progress-template", "download:total_size=%(progress.downloaded_bytes)s\ntrack=%(info.vcodec)s|%(info.acodec)s",
                "--progress-template", "postprocess:phase=finishing",
                "--ffmpeg-location", Path.GetDirectoryName(MediaTools.FindTool("ffmpeg"))!, "--format", FormatSelector(task.YoutubeFormat, task.MediaFormat!), "--output", OutputTemplate(task),
                "--match-filters", "!is_live & live_status!=?is_live & live_status!=?is_upcoming & live_status!=?post_live" }).ToList();
            if (task.MediaFormat != "mp4")
            {
                args.AddRange(["--extract-audio", "--audio-format", task.MediaFormat!]);
                if (task.MediaFormat is "mp3" or "m4a" or "opus") args.AddRange(["--audio-quality", "192K"]);
                if (task.MediaFormat == "opus") args.AddRange(["--postprocessor-args", "ExtractAudio+ffmpeg_o:-c:a opus -strict experimental -ac 2"]);
                if (task.MediaFormat == "mp3" && task.SpotifyTrack is null) args.AddRange(["--embed-thumbnail", "--convert-thumbnails", "jpg"]);
            }
            else args.AddRange(["--merge-output-format", "mp4", "--remux-video", "mp4"]);
            args.AddRange(["--", canonical.AbsoluteUri]);
            using var deadline = CancellationTokenSource.CreateLinkedTokenSource(token); deadline.CancelAfter(TimeSpan.FromHours(12));
            if (TestRunner is not null)
                await RunAsync(args, progress, deadline.Token).ConfigureAwait(false);
            else
                await MediaTools.RunAsync("yt-dlp", args, progress, deadline.Token, progressLine: line =>
                {
                    if (line == "phase=finishing")
                        phase?.Invoke("Finishing output");
                    else if (line.StartsWith("track=", StringComparison.Ordinal))
                    {
                        var codecs = line[6..].Split('|');
                        if (codecs.Length == 2)
                            phase?.Invoke(codecs[0] == "none" ? "Downloading audio" :
                                codecs[1] == "none" ? "Downloading video" : "Downloading media");
                    }
                }).ConfigureAwait(false);
            token.ThrowIfCancellationRequested();
            var result = prefix + task.MediaFormat;
            if (!File.Exists(result) || new FileInfo(result).Length == 0) throw new IOException("Video processing did not produce the requested output.");
            File.Move(result, task.PartPath, overwrite: false);
            completed = true;
        }
        finally { if (completed || !resumable) Cleanup(task); }
    }

    internal static void Cleanup(StoredDownload task)
    {
        var directory = Path.GetDirectoryName(task.PartPath)!;
        if (!Directory.Exists(directory)) return;
        var prefix = Path.GetFileName(task.PartPath) + ".yt.";
        // Only flat scratch files beginning with this GUID-based task's complete filename prefix.
        foreach (var file in Directory.EnumerateFiles(directory))
            if (Path.GetFileName(file).StartsWith(prefix, StringComparison.OrdinalIgnoreCase)) File.Delete(file);
    }
}
