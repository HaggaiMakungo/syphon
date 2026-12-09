using Syphon.Core;

namespace Syphon.Engine;

public sealed record DownloadRecoveryInfo(string Summary, string NextStep, string Action);

/// <summary>Fixed recovery copy; raw exception/tool output is never sent as guidance.</summary>
public static class DownloadRecovery
{
    internal static string Category(Exception error) => error switch
    {
        MediaToolException media => media.Category,
        UnauthorizedAccessException => "file-permission",
        IOException io when (io.HResult & 0xffff) is 112 or 39 || io.Message.StartsWith("Not enough disk space.", StringComparison.Ordinal) => "disk-full",
        HttpRequestException { HttpRequestError: HttpRequestError.SecureConnectionError } => "tls",
        HttpRequestException => "network",
        DownloadException { Failure: DownloadFailure.Timeout } => "network",
        _ => "unknown"
    };

    public static DownloadRecoveryInfo? Describe(StoredDownload task)
    {
        if (task.State != DownloadState.Failed) return null;
        var category = task.FailureCode;
        // Older histories stored bounded categories in Diagnostic instead of a separate field.
        if (category is null && task.Diagnostic is { } diagnostic)
        {
            if (diagnostic.StartsWith("HTTP ", StringComparison.Ordinal)) category = "http-" + diagnostic[5..];
            else if (diagnostic.StartsWith("Network:", StringComparison.Ordinal)) category = "network";
            else if (diagnostic.StartsWith("Tool:", StringComparison.Ordinal) && diagnostic.LastIndexOf("Category: ", StringComparison.Ordinal) is var index && index >= 0)
                category = diagnostic[(index + 10)..];
        }
        return category switch
        {
            "http-401" or "http-403" or "account-required" => new("The source needs permission or the saved link has expired.", "Open the original page, sign in if needed, then send a fresh link with Syphon This. Enable browser sign-in in the extension when the site requires it.", "source"),
            "http-404" or "http-410" or "unavailable" => new("This item is no longer available at the saved link.", "Check the original page. If the item is still available, send a new link with Syphon This.", "source"),
            "http-429" => new("The site is limiting download requests.", "Wait before retrying. Reduce simultaneous downloads if the site keeps limiting requests.", "retry"),
            "network" or "server" => new("The connection was interrupted or the server is unavailable.", "Check your internet connection, then retry. Saved parts will be reused when the source supports it.", task.RestartRequired ? "restart" : "retry"),
            "disk-full" => new("The destination disk is full.", "Free space on the destination drive, then retry. Keep the saved partial files in place.", task.RestartRequired ? "restart" : "retry"),
            "file-permission" => new("Syphon cannot write to the destination folder.", "Check that the drive is connected and the folder allows writing. Close apps using the file, then retry.", "retry"),
            "tls" => new("The site's secure connection could not be verified.", "Check your system clock and whether the site opens securely in your browser, then retry.", "retry"),
            "format-unavailable" => new("The selected quality is no longer available.", "Open the original video page and refresh Syphon This. Choose one of the available qualities and send it again.", "source"),
            "protected-media" => new("This item uses protected playback.", "Syphon cannot download DRM-protected media. Use the site's supported playback or offline options.", "none"),
            "unsupported-page" or "extractor-runtime" => new("Syphon could not resolve this page to a downloadable video.", "Check for a Syphon update, then try an individual video page with Syphon This.", "source"),
            "integrity" => new("The downloaded data did not pass verification.", "Restart this item to fetch a fresh copy. A file that failed verification has not been published.", "restart"),
            _ when task.RestartRequired => new("This download needs a fresh start.", "Its saved parts cannot safely be reused. Restart this item; completed playlist items will stay unchanged.", "restart"),
            _ => new("Syphon could not finish this download.", "Check your connection, the original page and the destination folder, then retry.", "retry")
        };
    }
}
