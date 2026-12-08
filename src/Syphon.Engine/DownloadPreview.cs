using System.Net.Http.Headers;

namespace Syphon.Engine;

public sealed record DownloadPreview(string Filename, long? Bytes, string Message);

public static class DownloadPreviewReader
{
    internal static string? ResponseFilename(HttpResponseMessage response)
    {
        ContentDispositionHeaderValue? disposition = response.Content.Headers.ContentDisposition;
        foreach (var candidate in new[] { disposition?.FileNameStar, disposition?.FileName?.Trim('"') })
        {
            var leaf = FilenameLeaf(candidate);
            if (leaf is not null) return DownloadCoordinator.SafeFilename(leaf);
        }
        var path = response.RequestMessage?.RequestUri?.AbsolutePath;
        if (path is null) return null;
        return DownloadCoordinator.NormalizeSuggestedFilename(
            Uri.UnescapeDataString(path[(path.LastIndexOf('/') + 1)..]));
    }

    internal static string? FilenameLeaf(string? value)
    {
        if (string.IsNullOrWhiteSpace(value)) return null;
        var leaf = value[(Math.Max(value.LastIndexOf('/'), value.LastIndexOf('\\')) + 1)..].Trim();
        return leaf.Trim('.').Length == 0 ? null : leaf;
    }

    // Optional headers only. Never download a body or resolve video qualities to enable queueing.
    public static async Task<DownloadPreview> ReadAsync(Uri url, CancellationToken token = default)
    {
        HttpDownloadEngine.ValidateUrl(url);
        if (!string.IsNullOrEmpty(url.UserInfo)) throw new ArgumentException("Use a link without embedded credentials.");
        var name = DownloadCoordinator.SuggestedBrowserFilename(url, MediaTools.IsManifestUrl(url.AbsoluteUri) ? "mp4" : null);
        if (PageVideoTools.IsKnownVideoPage(url) || MediaTools.IsManifestUrl(url.AbsoluteUri))
            return new(name, null, "Media details will be resolved when downloading.");
        using var budget = CancellationTokenSource.CreateLinkedTokenSource(token); budget.CancelAfter(TimeSpan.FromSeconds(3));
        try {
            using var client = new HttpClient(new HttpClientHandler { MaxAutomaticRedirections = 5 }) { Timeout = Timeout.InfiniteTimeSpan };
            using var request = new HttpRequestMessage(HttpMethod.Head, url);
            using var response = await client.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, budget.Token).ConfigureAwait(false);
            if (!response.IsSuccessStatusCode) return new(name, null, "Preview unavailable. You can still queue this link.");
            name = ResponseFilename(response) ?? name;
            return new(name, response.Content.Headers.ContentEncoding.Count == 0 ? response.Content.Headers.ContentLength : null,
                "Server preview; actual filename, size and resume support are checked when downloading.");
        } catch (Exception ex) when (ex is HttpRequestException or IOException or OperationCanceledException) {
            token.ThrowIfCancellationRequested();
            return new(name, null, "Preview unavailable. You can still queue this link.");
        }
    }
}

public sealed partial class DownloadCoordinator
{
    public static string? NormalizeSuggestedFilename(string? value) =>
        DownloadPreviewReader.FilenameLeaf(value) is { } leaf ? SafeFilename(leaf) : null;

    private void ResolveResponseDestination(Guid id, HttpResponseMessage response)
    {
        lock (gate)
        {
            var task = tasks[id];
            if (!task.ResolveFilenameFromResponse) return;
            var name = DownloadPreviewReader.ResponseFilename(response) ?? task.Filename;
            var folder = Path.GetDirectoryName(task.Destination)!;
            var destination = Path.Combine(folder, name);
            var extension = Path.GetExtension(name);
            var stem = Path.GetFileNameWithoutExtension(name);
            for (var number = 2; File.Exists(destination) || Directory.Exists(destination) ||
                tasks.Values.Any(other => other.Id != id && string.Equals(other.Destination, destination, StringComparison.OrdinalIgnoreCase)); number++)
            {
                if (number > 10000) throw new IOException("Too many files have that name. Choose a destination in Syphon.");
                destination = Path.Combine(folder, $"{stem} ({number}){extension}");
            }
            // Persist the choice before writing bytes. The task-owned scratch path stays stable.
            Set(task with { Destination = destination, ResolveFilenameFromResponse = false });
        }
    }
}
