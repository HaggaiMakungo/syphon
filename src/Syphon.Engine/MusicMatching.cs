using System.Net;
using System.Text;
using System.Text.Json;
using System.Text.RegularExpressions;

namespace Syphon.Engine;

public sealed record SpotifyTrack(string Title, string Artist, int DurationMs, Uri Artwork,
    string? Album = null, string? AlbumArtist = null, string? ReleaseDate = null, string? TrackNumber = null,
    string? DiscNumber = null, string? SpotifyUrl = null, string? PrimaryArtist = null, bool? Explicit = null);
public sealed record MusicMatch(SpotifyTrack Track, Uri Video, string VideoTitle, double VideoSeconds);

public static class MusicMatching
{
    public const int DurationToleranceSeconds = 5;

    private static readonly HttpClient Http = new(new HttpClientHandler { AllowAutoRedirect = false, UseCookies = false });

    public static async Task<MusicMatch?> FindAsync(string link, CancellationToken token)
    {
        var track = await ReadTrackAsync(link, token);
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
        timeout.CancelAfter(TimeSpan.FromSeconds(55));
        try { return await YoutubeTools.MatchMusicAsync(track, timeout.Token); }
        catch (OperationCanceledException) when (!token.IsCancellationRequested)
        { throw new IOException("Track matching timed out. Try again."); }
        catch (JsonException ex) { throw new IOException("Search results could not be read.", ex); }
    }

    public static async Task<SpotifyTrack> ReadTrackAsync(string link, CancellationToken token)
    {
        if (!Uri.TryCreate(link, UriKind.Absolute, out var url) || url.Scheme != "https" ||
            url.Host != "open.spotify.com" || !url.IsDefaultPort || url.UserInfo.Length != 0 ||
            !Regex.IsMatch(url.AbsolutePath, @"^/track/[A-Za-z0-9]{22}/?$"))
            throw new ArgumentException("Paste a Spotify track link.");
        var id = url.AbsolutePath.TrimEnd('/').Split('/')[^1];
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
        timeout.CancelAfter(TimeSpan.FromSeconds(55));
        try
        {
            using var json = await ReadEmbedAsync("track", id, timeout.Token);
            var entity = Entity(json);
            if (entity.GetProperty("id").GetString() != id || entity.GetProperty("type").GetString() != "track")
                throw new IOException("Spotify returned a different track.");
            var title = MediaTags.Clean(entity.GetProperty("name").GetString());
            var artists = entity.GetProperty("artists").EnumerateArray()
                .Select(item => MediaTags.Clean(item.GetProperty("name").GetString())).Where(name => name.Length != 0).ToArray();
            var artist = string.Join(", ", artists);
            var duration = entity.GetProperty("duration").GetInt32();
            var art = FindArtwork(entity) ?? await ReadPublicArtworkAsync("track", id, timeout.Token);
            if (title.Length == 0 || artist.Length == 0 || duration <= 0 || art is null)
                throw new IOException("Spotify did not provide the title, artist, duration and artwork needed to match this track.");
            var trackUrl = "https://open.spotify.com/track/" + id;
            var track = new SpotifyTrack(title, artist, duration, art, ReleaseDate: ReleaseDate(entity),
                SpotifyUrl: trackUrl, PrimaryArtist: artists[0], Explicit: Explicit(entity));
            return await EnrichTrackAsync(track, timeout.Token);
        }
        catch (OperationCanceledException) when (!token.IsCancellationRequested) { throw new IOException("Track matching timed out. Try again."); }
        catch (Exception ex) when (ex is JsonException or KeyNotFoundException or InvalidOperationException or HttpRequestException or FormatException)
        { throw new IOException("Track details or search results could not be read.", ex); }
    }

    public sealed record AlbumTrack(string Title, string Url, string Artist, int DurationMs, string? TrackNumber = null, string? DiscNumber = null, bool? Explicit = null);
    public sealed record Album(string Title, AlbumTrack[] Tracks, Uri? Artwork, string Kind, string? Artist, string? ReleaseDate);

    public static async Task<Album> ReadAlbumAsync(string link, CancellationToken token)
    {
        if (!Uri.TryCreate(link, UriKind.Absolute, out var url) || url.Scheme != "https" ||
            url.Host != "open.spotify.com" || !url.IsDefaultPort || url.UserInfo.Length != 0 ||
            !Regex.IsMatch(url.AbsolutePath, @"^/(album|playlist)/[A-Za-z0-9]{22}/?$"))
            throw new ArgumentException("Paste a Spotify album or playlist link.");
        var parts = url.AbsolutePath.Trim('/').Split('/');
        var kind = parts[0];
        var id = parts[1];
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
        timeout.CancelAfter(TimeSpan.FromSeconds(20));
        try
        {
            using var json = await ReadEmbedAsync(kind, id, timeout.Token);
            var entity = Entity(json);
            if (entity.GetProperty("id").GetString() != id || entity.GetProperty("type").GetString() != kind)
                throw new IOException("Spotify returned a different collection.");
            var tracks = new List<AlbumTrack>();
            foreach (var item in entity.GetProperty("trackList").EnumerateArray())
            {
                var uri = item.GetProperty("uri").GetString();
                if (uri is null || !Regex.IsMatch(uri, @"^spotify:track:[A-Za-z0-9]{22}$")) continue;
                var title = MediaTags.Clean(item.GetProperty("title").GetString());
                var artist = MediaTags.Clean(item.GetProperty("subtitle").GetString());
                var duration = item.GetProperty("duration").GetInt32();
                if (title.Length != 0 && artist.Length != 0 && duration > 0)
                    tracks.Add(new(title, "https://open.spotify.com/track/" + uri[14..], artist, duration, Explicit: Explicit(item)));
            }
            if (tracks.Count == 0) throw new IOException("Spotify did not list any tracks for this collection.");
            var publicMetadata = await ReadOptionalPublicMetadataAsync(kind, id, timeout.Token);
            var positions = kind == "album" ? AlbumPositions(publicMetadata) : [];
            var artwork = FindArtwork(entity) ?? PublicArtwork(publicMetadata);
            var release = ReleaseDate(entity) ?? publicMetadata.FirstOrDefault(item => item.Key == "music:release_date").Value;
            return new(MediaTags.Clean(entity.GetProperty("name").GetString()), tracks.Select(track =>
            {
                if (!positions.TryGetValue(track.Url, out var position)) return track;
                return track with { TrackNumber = position.Track, DiscNumber = position.Disc };
            }).ToArray(), artwork, kind, Text(entity, "subtitle"), release);
        }
        catch (OperationCanceledException) when (!token.IsCancellationRequested)
        { throw new IOException("Loading Spotify details timed out."); }
        catch (Exception ex) when (ex is JsonException or KeyNotFoundException or InvalidOperationException or HttpRequestException)
        { throw new IOException("Spotify collection details could not be read.", ex); }
    }

    public static async Task<MusicMatch?> FindAlbumTrackAsync(Album album, string trackLink, CancellationToken token)
    {
        var track = album.Tracks.FirstOrDefault(item => item.Url == trackLink)
            ?? throw new ArgumentException("Select a track from the loaded album.");
        if (album.Kind == "playlist")
            return await FindAsync(track.Url, token);
        var artwork = album.Artwork ?? (await ReadTrackAsync(track.Url, token)).Artwork;
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
        timeout.CancelAfter(TimeSpan.FromSeconds(55));
        try { return await YoutubeTools.MatchMusicAsync(new(track.Title, track.Artist, track.DurationMs, artwork,
            album.Title, album.Artist, album.ReleaseDate, track.TrackNumber, track.DiscNumber, track.Url, FirstArtist(track.Artist), track.Explicit), timeout.Token); }
        catch (OperationCanceledException) when (!token.IsCancellationRequested)
        { throw new IOException("Track matching timed out. Try again."); }
        catch (JsonException ex) { throw new IOException("Search results could not be read.", ex); }
    }

    public static async Task<MusicMatch> InspectReviewedVersionAsync(Album collection, string title, string videoLink, CancellationToken token)
    {
        var tracks = collection.Tracks.Where(track => track.Title == title).DistinctBy(track => track.Url).ToArray();
        if (tracks.Length != 1) throw new ArgumentException("The collection must contain one track with that title.");
        var row = tracks[0];
        var track = collection.Kind == "album" && collection.Artwork is { } cover
            ? new SpotifyTrack(row.Title, row.Artist, row.DurationMs, cover, collection.Title, collection.Artist,
                collection.ReleaseDate, row.TrackNumber, row.DiscNumber, row.Url, Explicit: row.Explicit)
            : await ReadTrackAsync(row.Url, token);
        return await InspectReviewedVersionAsync(track, videoLink, token);
    }

    public static async Task<MusicMatch> InspectReviewedVersionAsync(SpotifyTrack track, string videoLink, CancellationToken token)
    {
        if (!Uri.TryCreate(videoLink, UriKind.Absolute, out var url) || url.Scheme != "https" || url.UserInfo.Length != 0)
            throw new ArgumentException("Paste an individual YouTube video link.");
        var canonical = YoutubeTools.CanonicalUrl(url);
        var info = await YoutubeTools.InspectAsync(canonical, token);
        if (!info.HasAudio || info.Duration is not double seconds || !double.IsFinite(seconds) || seconds <= 0)
            throw new IOException("This video does not expose audio and a duration.");
        return new(track, canonical, info.Title ?? "YouTube video", seconds);
    }

    private static string? Text(JsonElement element, string key) =>
        element.TryGetProperty(key, out var value) && value.ValueKind == JsonValueKind.String ? value.GetString() : null;

    private static bool? Explicit(JsonElement entity) => entity.TryGetProperty("isExplicit", out var value) &&
        value.ValueKind is JsonValueKind.True or JsonValueKind.False ? value.GetBoolean() : null;

    private static string? ReleaseDate(JsonElement entity) =>
        entity.TryGetProperty("releaseDate", out var date) && date.ValueKind == JsonValueKind.Object
            ? Text(date, "isoString")?.Split('T')[0] : null;

    private static string FirstArtist(string artists) => artists.Split(',', 2)[0].Trim();

    private static async Task<SpotifyTrack> EnrichTrackAsync(SpotifyTrack track, CancellationToken token)
    {
        using var budget = CancellationTokenSource.CreateLinkedTokenSource(token);
        budget.CancelAfter(TimeSpan.FromSeconds(8));
        try
        {
            var meta = await ReadPublicMetadataAsync(new Uri(track.SpotifyUrl!), budget.Token);
            var albumLink = meta.FirstOrDefault(item => item.Key == "music:album").Value;
            var enriched = track with
            {
                TrackNumber = meta.FirstOrDefault(item => item.Key == "music:album:track").Value,
                DiscNumber = meta.FirstOrDefault(item => item.Key == "music:album:disc").Value
            };
            if (albumLink is null || !Regex.IsMatch(albumLink, @"^https://open\.spotify\.com/album/[A-Za-z0-9]{22}$"))
                return enriched;
            using var albumJson = await ReadEmbedAsync("album", albumLink.Split('/')[^1], budget.Token);
            var album = Entity(albumJson);
            return enriched with { Album = Text(album, "name"), AlbumArtist = Text(album, "subtitle"),
                ReleaseDate = track.ReleaseDate ?? ReleaseDate(album) };
        }
        catch (OperationCanceledException) when (!token.IsCancellationRequested) { return track; }
        catch (Exception ex) when (ex is IOException or HttpRequestException or JsonException or KeyNotFoundException or InvalidOperationException)
        { return track; }
    }

    private static Dictionary<string, (string? Track, string? Disc)> AlbumPositions((string Key, string Value)[] metadata)
    {
        var result = new Dictionary<string, (string?, string?)>(StringComparer.Ordinal);
        string? track = null;
        foreach (var (key, value) in metadata)
        {
            if (key == "music:song") { track = value; result.TryAdd(track, (null, null)); }
            else if (track is not null && key is "music:song:disc" or "music:song:track" && int.TryParse(value, out var n) && n > 0)
            {
                var position = result[track];
                result[track] = key.EndsWith(":disc", StringComparison.Ordinal) ? (position.Item1, value) : (value, position.Item2);
            }
        }
        return result;
    }

    private static async Task<(string Key, string Value)[]> ReadOptionalPublicMetadataAsync(string kind, string id, CancellationToken token)
    {
        using var budget = CancellationTokenSource.CreateLinkedTokenSource(token);
        budget.CancelAfter(TimeSpan.FromSeconds(5));
        try { return await ReadPublicMetadataAsync(new Uri($"https://open.spotify.com/{kind}/{id}"), budget.Token); }
        catch (OperationCanceledException) when (!token.IsCancellationRequested) { return []; }
        catch (Exception ex) when (ex is IOException or HttpRequestException) { return []; }
    }

    private static async Task<Uri?> ReadPublicArtworkAsync(string kind, string id, CancellationToken token) =>
        PublicArtwork(await ReadOptionalPublicMetadataAsync(kind, id, token));

    private static Uri? PublicArtwork((string Key, string Value)[] metadata) =>
        Uri.TryCreate(metadata.FirstOrDefault(item => item.Key == "og:image").Value, UriKind.Absolute, out var url) && IsArtwork(url)
            ? NormalizeArtwork(url) : null;

    private static Uri NormalizeArtwork(Uri url) => new("https://i.scdn.co" + url.AbsolutePath);

    private static async Task<(string Key, string Value)[]> ReadPublicMetadataAsync(Uri uri, CancellationToken token)
    {
        var html = Encoding.UTF8.GetString(await ReadAsync(uri, 2 * 1024 * 1024, token));
        return Regex.Matches(html, "<meta (?:name|property)=\"(music:[^\"]+|og:image)\" content=\"([^\"]*)\"")
            .Select(match => (match.Groups[1].Value, WebUtility.HtmlDecode(match.Groups[2].Value))).ToArray();
    }

    private static Uri? FindArtwork(JsonElement entity)
    {
        if (!entity.TryGetProperty("visualIdentity", out var identity) || identity.ValueKind != JsonValueKind.Object ||
            !identity.TryGetProperty("image", out var images) || images.ValueKind != JsonValueKind.Array)
            return null;
        return images.EnumerateArray()
            .Where(image => image.TryGetProperty("maxWidth", out var width) && width.TryGetInt32(out var n) && n <= 640)
            .OrderByDescending(image => image.GetProperty("maxWidth").GetInt32())
            .Select(image => Uri.TryCreate(image.GetProperty("url").GetString(), UriKind.Absolute, out var value) ? value : null)
            .Where(IsArtwork).Select(url => NormalizeArtwork(url!)).FirstOrDefault();
    }

    private static JsonElement Entity(JsonDocument json) =>
        json.RootElement.GetProperty("props").GetProperty("pageProps").GetProperty("state").GetProperty("data").GetProperty("entity");

    private static async Task<JsonDocument> ReadEmbedAsync(string kind, string id, CancellationToken token)
    {
        var html = Encoding.UTF8.GetString(await ReadAsync(new Uri($"https://open.spotify.com/embed/{kind}/{id}"), 2 * 1024 * 1024, token));
        var match = Regex.Match(html, "<script[^>]+id=\"__NEXT_DATA__\"[^>]*>(.*?)</script>", RegexOptions.Singleline);
        if (!match.Success) throw new IOException("Spotify did not provide the requested details.");
        return JsonDocument.Parse(match.Groups[1].Value);
    }

    internal static bool IsArtwork(Uri? url) => url is not null && url.Scheme == "https" && url.IsDefaultPort &&
        url.UserInfo.Length == 0 && url.Host is ("i.scdn.co" or "image-cdn-ak.spotifycdn.com" or "image-cdn-fa.spotifycdn.com") &&
        Regex.IsMatch(url.AbsolutePath, @"^/image/[a-fA-F0-9]{16,128}$");

    public static async Task<string?> PreviewArtworkAsync(Uri url, CancellationToken token)
    {
        using var budget = CancellationTokenSource.CreateLinkedTokenSource(token);
        budget.CancelAfter(TimeSpan.FromSeconds(5));
        try { return "data:image/jpeg;base64," + Convert.ToBase64String(await ReadArtworkAsync(url, budget.Token)); }
        catch (OperationCanceledException) when (!token.IsCancellationRequested) { return null; }
        catch (Exception ex) when (ex is IOException or HttpRequestException) { return null; }
    }

    internal static async Task<byte[]> ReadArtworkAsync(Uri url, CancellationToken token)
    {
        if (!IsArtwork(url)) throw new IOException("Invalid Spotify artwork URL.");
        byte[] bytes;
        try { bytes = await ReadAsync(NormalizeArtwork(url), 2 * 1024 * 1024, token); }
        catch (Exception ex) when (ex is IOException or HttpRequestException)
        { bytes = await ReadAsync(new Uri("https://image-cdn-ak.spotifycdn.com" + url.AbsolutePath), 2 * 1024 * 1024, token); }
        if (bytes.Length < 3 || bytes[0] != 0xff || bytes[1] != 0xd8 || bytes[2] != 0xff)
            throw new IOException("Spotify artwork is not a JPEG.");
        return bytes;
    }

    internal static async Task EmbedArtworkAsync(string path, SpotifyTrack track, CancellationToken token)
    {
        var cover = path + ".spotify.jpg";
        var tagged = path + ".spotify.mp3";
        using var budget = CancellationTokenSource.CreateLinkedTokenSource(token);
        budget.CancelAfter(TimeSpan.FromSeconds(30));
        try
        {
            File.Delete(tagged);
            await File.WriteAllBytesAsync(cover, await ReadArtworkAsync(track.Artwork, budget.Token), budget.Token);
            var args = new List<string> { "-nostdin", "-v", "error", "-n", "-i", path, "-f", "image2", "-pattern_type", "none", "-i", cover,
                "-map", "0:a:0", "-map", "1:v:0", "-map_metadata", "-1", "-c", "copy",
                "-disposition:v:0", "attached_pic", "-id3v2_version", "3", "-metadata:s:v:0", "comment=Cover (front)" };
            foreach (var (key, value) in new (string, string?)[] { ("title", track.Title), ("artist", track.Artist),
                ("album", track.Album), ("album_artist", track.AlbumArtist), ("date", track.ReleaseDate), ("spotify_release_date", track.ReleaseDate),
                ("track", track.TrackNumber), ("disc", track.DiscNumber), ("spotify_url", track.SpotifyUrl),
                ("spotify_duration_ms", track.DurationMs.ToString(System.Globalization.CultureInfo.InvariantCulture)),
                ("explicit", track.Explicit is bool explicitTrack ? (explicitTrack ? "1" : "0") : null) })
                if (MediaTags.Clean(value) is { Length: > 0 } text)
                    args.AddRange(["-metadata", key + "=" + text]);
            args.Add(tagged);
            await MediaTools.RunAsync("ffmpeg", args, null, budget.Token);
            File.Move(tagged, path, overwrite: true);
        }
        catch (OperationCanceledException) when (!token.IsCancellationRequested)
        { throw new IOException("Adding Spotify artwork timed out. Resume to try again."); }
        catch (HttpRequestException ex)
        { throw new IOException("Spotify artwork could not be downloaded. Resume to try again.", ex); }
        finally
        {
            foreach (var scratch in new[] { cover, tagged })
                try { File.Delete(scratch); } catch (IOException) { } catch (UnauthorizedAccessException) { }
        }
    }

    private static async Task<byte[]> ReadAsync(Uri url, int maximum, CancellationToken token)
    {
        using var response = await Http.GetAsync(url, HttpCompletionOption.ResponseHeadersRead, token);
        if (response.StatusCode != HttpStatusCode.OK) throw new IOException("Spotify did not return the requested information.");
        await using var input = await response.Content.ReadAsStreamAsync(token);
        using var output = new MemoryStream();
        var buffer = new byte[8192];
        int read;
        while ((read = await input.ReadAsync(buffer, token)) != 0)
        {
            if (output.Length + read > maximum) throw new IOException("Spotify response was too large.");
            output.Write(buffer, 0, read);
        }
        return output.ToArray();
    }

    private static string Normalize(string value) => string.Join(' ', Regex.Matches(value.Normalize(NormalizationForm.FormKC).ToLowerInvariant(), @"[\p{L}\p{N}]+").Select(m => m.Value));

    private static string SongWords(string title) => Regex.Replace(Normalize(title), @"\bsix\b", "6");

    internal static IEnumerable<string> RecoveryQueries(SpotifyTrack track)
    {
        var artist = track.PrimaryArtist ?? track.Artist;
        var title = Regex.Replace(track.Title, @"\b6\b", "Six");
        if (title == track.Title) title = Regex.Replace(title, @"\bSix\b", "6", RegexOptions.IgnoreCase);
        yield return $"{artist} {title} official audio";
        yield return $"{artist} {track.Title} lyrics";
        if (!string.IsNullOrWhiteSpace(track.Album))
            yield return $"{artist} {track.Title} {track.Album}";
    }

    internal static int UploadPreference(string title)
    {
        var words = Normalize(title);
        if (Regex.IsMatch(words, @"\b(?:official video|music video)\b")) return 2;
        return Regex.IsMatch(words, @"\b(?:audio|lyrics|lyric video)\b") ? 0 : 1;
    }

    internal static MusicMatch? Pick(SpotifyTrack track, IEnumerable<JsonElement> entries) =>
        Candidates(track, entries, DurationToleranceSeconds).MinBy(candidate => (UploadPreference(candidate.VideoTitle), Math.Abs(candidate.VideoSeconds - track.DurationMs / 1000d)));

    internal static IEnumerable<MusicMatch> NearMatches(SpotifyTrack track, IEnumerable<JsonElement> entries) =>
        Candidates(track, entries, 8).OrderBy(candidate => UploadPreference(candidate.VideoTitle)).ThenBy(candidate => Math.Abs(candidate.VideoSeconds - track.DurationMs / 1000d));

    private static IEnumerable<MusicMatch> Candidates(SpotifyTrack track, IEnumerable<JsonElement> entries, int window)
    {
        static string Text(JsonElement entry, string key) => entry.TryGetProperty(key, out var value) && value.ValueKind == JsonValueKind.String ? value.GetString()! : "";
        var title = SongWords(track.Title);
        var artist = Normalize(track.PrimaryArtist ?? track.Artist);
        var expected = track.DurationMs / 1000d;

        foreach (var entry in entries)
        {
            var id = Text(entry, "id");
            if (!Regex.IsMatch(id, @"^[A-Za-z0-9_-]{11}$") ||
                !entry.TryGetProperty("duration", out var duration) || duration.ValueKind != JsonValueKind.Number ||
                !duration.TryGetDouble(out var seconds) || !double.IsFinite(seconds) || Math.Abs(seconds - expected) > window)
                continue;
            var candidateTitle = Text(entry, "title");
            var words = SongWords(candidateTitle);
            var channel = Normalize(Text(entry, "channel") + " " + Text(entry, "uploader"));
            var cleanTitle = Regex.Replace(words, @"(?: (?:official (?:music )?video|official audio|music video|lyrics|lyric video|audio|hd|4k))+$", "");
            if (cleanTitle != title && cleanTitle != artist + " " + title && cleanTitle != title + " " + artist) continue;
            if (!(" " + words + " " + channel + " ").Contains(" " + artist + " ", StringComparison.Ordinal)) continue;
            yield return new(track, new("https://www.youtube.com/watch?v=" + id), candidateTitle, seconds);
        }

    }
}
