using Syphon.Core;
using Syphon.Engine;
using static System.FormattableString;

namespace Syphon.App.Floating;

public enum TransferKind { Active, Queued, Paused, Retrying, Failed, Done }
public enum ProblemIcon { Network, Link, Disk, Alert }
public enum ProblemAction { None, RetryNow, Retry, Restart }

public sealed record TransferProblem(ProblemIcon Icon, string Title, string Text, string Line, ProblemAction Action);

public sealed record TransferRow(
    Guid Id, string Name, string Destination, DownloadState Source, TransferKind Kind, double Fraction,
    string State, string Headline, string Meta, TransferProblem? Problem, IReadOnlyList<double> History,
    bool JustDone, bool Leaving, bool RestartRequired);

public sealed record FloatingSummary(
    double BytesPerSecond, int Active, int Queued, int Attention, bool AllDone, int FinishedCount, long FinishedBytes);

public sealed record FloatingSnapshot(
    IReadOnlyList<TransferRow> Rows, FloatingSummary Summary, IReadOnlyList<TransferRow> NewlyFinished);

public static class TransferText
{
    private const double KB = 1024, MB = KB * 1024, GB = MB * 1024;

    public static string Size(long bytes) => bytes >= GB ? Invariant($"{bytes / GB:0.00} GB")
        : bytes >= MB ? Invariant($"{bytes / MB:0} MB")
        : Invariant($"{bytes / KB:0} KB");

    public static string Speed(double bytesPerSecond) => bytesPerSecond >= MB || bytesPerSecond < 1
        ? Invariant($"{bytesPerSecond / MB:0.0} MB/s")
        : Invariant($"{bytesPerSecond / KB:0} KB/s");
}

/// <summary>Turns engine snapshots into what the floating window shows. Remembers only window-local state.</summary>
public sealed class FloatingTransferList(DateTimeOffset since)
{
    public const int HistoryLength = 60;
    private static readonly TimeSpan Glow = TimeSpan.FromSeconds(8);
    private static readonly TimeSpan Leave = TimeSpan.FromSeconds(0.6);

    private readonly HashSet<Guid> hidden = [];
    private readonly Dictionary<Guid, DateTimeOffset> finishedSeen = [];
    private readonly Dictionary<Guid, long> tally = [];
    private readonly Dictionary<Guid, List<double>> histories = [];
    private bool wasAllDone;

    /// <summary>Takes a row off this window only; the download itself is untouched.</summary>
    public void Hide(Guid id) => hidden.Add(id);

    public void Restore(Guid id) => hidden.Remove(id);

    public FloatingSnapshot Update(IReadOnlyList<StoredDownload> tasks, DateTimeOffset now)
    {
        var unfinished = tasks.Count(t => t.State is not (DownloadState.Completed or DownloadState.Cancelled) && !hidden.Contains(t.Id));
        // A new batch after "all done" starts a new tally.
        if (wasAllDone && unfinished > 0)
            tally.Clear();

        var rows = new List<TransferRow>();
        var newlyFinished = new List<TransferRow>();
        foreach (var task in tasks)
        {
            if (task.State == DownloadState.Cancelled)
                continue;

            var done = task.State == DownloadState.Completed;
            var isNew = false;
            var seen = now;
            if (done)
            {
                if (task.FinishedAt is not { } finished || finished < since)
                    continue;
                if (!finishedSeen.TryGetValue(task.Id, out seen))
                {
                    seen = finishedSeen[task.Id] = now;
                    tally[task.Id] = task.Total ?? task.Received;
                    isNew = true;
                }
                if (now - seen >= Glow + Leave)
                    continue;
            }
            else
            {
                finishedSeen.Remove(task.Id);
            }

            if (hidden.Contains(task.Id))
                continue;

            var row = Describe(task, now, Record(task), done && now - seen < Glow, done && now - seen >= Glow);
            rows.Add(row);
            if (isNew)
                newlyFinished.Add(row);
        }

        var allDone = tally.Count > 0 && unfinished == 0;
        wasAllDone = allDone;
        var summary = new FloatingSummary(
            rows.Where(r => r.Kind == TransferKind.Active).Sum(r => r.History[^1]),
            rows.Count(r => r.Kind == TransferKind.Active),
            rows.Count(r => r.Kind == TransferKind.Queued),
            rows.Count(r => r.Problem is not null),
            allDone,
            tally.Count,
            tally.Values.Sum());
        return new FloatingSnapshot(rows, summary, newlyFinished);
    }

    private IReadOnlyList<double> Record(StoredDownload task)
    {
        if (!histories.TryGetValue(task.Id, out var history))
            history = histories[task.Id] = [];
        history.Add(KindOf(task.State) == TransferKind.Active ? Math.Max(0, task.BytesPerSecond) : 0);
        if (history.Count > HistoryLength)
            history.RemoveAt(0);
        return history.ToArray();
    }

    private static TransferKind KindOf(DownloadState state) => state switch
    {
        DownloadState.Queued => TransferKind.Queued,
        DownloadState.Paused or DownloadState.Cancelled => TransferKind.Paused,
        DownloadState.RetryWaiting => TransferKind.Retrying,
        DownloadState.Failed => TransferKind.Failed,
        DownloadState.Completed => TransferKind.Done,
        _ => TransferKind.Active
    };

    private static TransferRow Describe(StoredDownload task, DateTimeOffset now, IReadOnlyList<double> history, bool justDone, bool leaving)
    {
        var kind = KindOf(task.State);
        var total = task.Total ?? task.EstimatedTotal ?? 0;
        var fraction = kind == TransferKind.Done ? 1 : total > 0 ? Math.Clamp((double)task.Received / total, 0, 1) : 0;
        var percent = $"{(int)Math.Floor(fraction * 100)}%";
        var approximate = task.Total is null && total > 0 ? "~" : "";
        var progress = total > 0 ? $"{TransferText.Size(task.Received)} of {approximate}{TransferText.Size(total)} · {percent}"
            : $"{TransferText.Size(task.Received)} downloaded";
        var problem = kind switch
        {
            TransferKind.Retrying => Waiting(task, now),
            TransferKind.Failed => Failure(task),
            _ => null
        };

        var state = kind switch
        {
            TransferKind.Done => "Done",
            TransferKind.Queued => "Queued",
            TransferKind.Retrying => "Retrying",
            TransferKind.Failed => "Failed",
            _ => total > 0 ? percent : "…"
        };
        var headline = problem?.Title ?? task.State switch
        {
            DownloadState.Downloading => TransferText.Speed(task.BytesPerSecond),
            DownloadState.Starting => "Connecting…",
            DownloadState.Pausing => "Pausing…",
            DownloadState.Assembling => "Assembling…",
            DownloadState.Publishing => "Saving…",
            DownloadState.Completed => "Completed",
            _ => state == "Queued" ? "Queued" : "Paused"
        };
        var meta = problem?.Line ?? kind switch
        {
            TransferKind.Done => $"Finished · {TransferText.Size(task.Total ?? task.Received)}",
            // The engine's own message explains a scheduled wait better than "free slot" would.
            TransferKind.Queued when task.Message.StartsWith("Waiting for the scheduled", StringComparison.Ordinal) => task.Message,
            TransferKind.Queued => total > 0 ? $"{approximate}{TransferText.Size(total)} · waiting for a free slot" : "Waiting for a free slot",
            _ => progress
        };

        return new TransferRow(task.Id, task.Filename, task.Destination, task.State, kind, fraction,
            state, headline, meta, problem, history, justDone, leaving, task.RestartRequired);
    }

    private static string Kept(StoredDownload task) =>
        task.Received > 0 && !task.RestartRequired ? " Your downloaded parts are kept." : "";

    private static TransferProblem Waiting(StoredDownload task, DateTimeOffset now)
    {
        var seconds = Math.Max(0, (int)Math.Ceiling(((task.RetryAt ?? now) - now).TotalSeconds));
        var busy = task.Diagnostic is { } d && (d == "HTTP 429" || d.StartsWith("HTTP 5", StringComparison.Ordinal));
        var title = busy ? "Server busy" : "Connection lost";
        var cause = busy ? "The server is busy." : "The server stopped responding.";
        return new TransferProblem(ProblemIcon.Network, title,
            $"{cause} Syphon will try again in {seconds} s.{Kept(task)}",
            $"{title} · retrying in {seconds} s", ProblemAction.RetryNow);
    }

    private static TransferProblem Failure(StoredDownload task)
    {
        var recovery = DownloadRecovery.Describe(task)!;
        var code = task.FailureCode ?? "";
        var action = task.RestartRequired || recovery.Action == "restart" ? ProblemAction.Restart
            : recovery.Action == "retry" ? ProblemAction.Retry
            : ProblemAction.None;

        if (code is "http-401" or "http-403" or "account-required" || DownloadCoordinator.NeedsFreshBrowserLink(task))
            return new TransferProblem(ProblemIcon.Link, "Link expired",
                "The saved link no longer gives Syphon access to this file. Reopen the download page in your browser, sign in if needed, and send the same direct link to Syphon again." +
                (task.Received > 0 ? " Your downloaded parts are still saved." : ""),
                "Link expired · send it again from your browser", ProblemAction.None);

        if (code is "network" or "server")
            return new TransferProblem(ProblemIcon.Network, "Connection lost",
                $"{recovery.Summary} Check your internet connection, then retry.{Kept(task)}",
                "Connection lost · retry when you're back online",
                action == ProblemAction.Retry ? ProblemAction.RetryNow : action);

        if (code == "disk-full")
        {
            var drive = Path.GetPathRoot(task.Destination)?.TrimEnd('\\', '/') is { Length: > 0 } root ? root : "the drive";
            var missing = (task.Total ?? task.EstimatedTotal) - task.Received;
            var text = missing is > 0
                ? $"{drive} needs {TransferText.Size(missing.Value)} more to finish this file."
                : $"{drive} is full.";
            var line = missing is > 0
                ? $"Disk full · {drive} needs {TransferText.Size(missing.Value)} more"
                : $"Disk full · free up space on {drive}";
            return new TransferProblem(ProblemIcon.Disk, "Not enough space",
                $"{text} Free up space, then retry.{Kept(task)}", line, action);
        }

        var title = code switch
        {
            "http-404" or "http-410" or "unavailable" => "File unavailable",
            "http-429" => "Server busy",
            "file-permission" => "Can't save here",
            "tls" => "Connection not secure",
            "format-unavailable" => "Quality unavailable",
            "protected-media" => "Protected media",
            "integrity" => "Verification failed",
            _ => "Download failed"
        };
        return new TransferProblem(ProblemIcon.Alert, title, $"{recovery.Summary} {recovery.NextStep}", recovery.Summary, action);
    }
}
