using Syphon.App.Floating;
using Syphon.Core;
using Syphon.Engine;

namespace Syphon.App.Tests;

internal static class FloatingTransferListTests
{
    private static readonly DateTimeOffset Start = new(2026, 12, 9, 12, 0, 0, TimeSpan.Zero);
    private const long GB = 1024L * 1024 * 1024;
    private const long MB = 1024L * 1024;

    public static int Run()
    {
        var tests = new (string Name, Action Body)[]
        {
            ("downloading row shows percent, speed and sizes", DownloadingRow),
            ("queued and paused rows say so", QueuedAndPaused),
            ("history finished before the session and cancelled items are not listed", HistoryHidden),
            ("a finished download glows, leaves, then drops off", FinishedFades),
            ("all done keeps a tally until new work arrives", AllDoneTally),
            ("a cleared finished row stays gone and stays counted", ClearedRow),
            ("a hidden row can be brought back", HideAndRestore),
            ("retry wait reports a countdown and offers retry now", RetryWaiting),
            ("refused link reports link expired without retry", LinkExpired),
            ("full disk reports how much space is needed", DiskFull),
            ("source errors offer no retry and restart errors say restart", OtherFailures),
            ("summary counts active, queued and attention", SummaryCounts),
            ("speed history keeps the latest sixty samples", SpeedHistory),
            ("sizes and speeds use readable units", Units),
            ("removing the only unfinished row keeps the tally", RemoveKeepsTally),
        };

        var failed = 0;
        foreach (var (name, body) in tests)
        {
            try { body(); Console.WriteLine($"PASS {name}"); }
            catch (Exception ex) { failed++; Console.WriteLine($"FAIL {name}: {ex.Message}"); }
        }
        Console.WriteLine($"{tests.Length - failed}/{tests.Length} passed");
        return failed == 0 ? 0 : 1;
    }

    private static StoredDownload Task(string name, DownloadState state, long received = 0, long? total = null) => new()
    {
        Url = "https://example.test/" + name,
        Destination = @"D:\Downloads\" + name,
        PartPath = @"D:\Downloads\." + name + ".syphon-part",
        State = state,
        Received = received,
        Committed = received,
        Total = total,
    };

    private static FloatingSnapshot Once(params StoredDownload[] tasks) => new FloatingTransferList(Start).Update(tasks, Start);

    private static TransferRow Row(StoredDownload task) => Once(task).Rows.Single();

    private static void Equal<T>(T expected, T actual)
    {
        if (!EqualityComparer<T>.Default.Equals(expected, actual))
            throw new Exception($"expected '{expected}', got '{actual}'");
    }

    private static void DownloadingRow()
    {
        var row = Row(Task("a.iso", DownloadState.Downloading, 3 * GB, 4 * GB) with { BytesPerSecond = 8.5 * MB });
        Equal("a.iso", row.Name);
        Equal(TransferKind.Active, row.Kind);
        Equal("75%", row.State);
        Equal("8.5 MB/s", row.Headline);
        Equal("3.00 GB of 4.00 GB · 75%", row.Meta);
        Equal(0.75, row.Fraction);
    }

    private static void QueuedAndPaused()
    {
        var queued = Row(Task("q.mkv", DownloadState.Queued, 0, 2 * GB));
        Equal(TransferKind.Queued, queued.Kind);
        Equal("Queued", queued.State);
        Equal("2.00 GB · waiting for a free slot", queued.Meta);

        var paused = Row(Task("p.zip", DownloadState.Paused, GB, 4 * GB));
        Equal(TransferKind.Paused, paused.Kind);
        Equal("Paused", paused.Headline);
        Equal("25%", paused.State);
    }

    private static void HistoryHidden()
    {
        var old = Task("old.zip", DownloadState.Completed, MB, MB) with { FinishedAt = Start.AddHours(-1) };
        var cancelled = Task("gone.zip", DownloadState.Cancelled);
        var snapshot = Once(old, cancelled);
        Equal(0, snapshot.Rows.Count);
        Equal(0, snapshot.Summary.FinishedCount);
    }

    private static void FinishedFades()
    {
        var list = new FloatingTransferList(Start);
        var running = Task("a.iso", DownloadState.Downloading, MB, 2 * MB);
        list.Update([running], Start);
        var done = running with { State = DownloadState.Completed, Received = 2 * MB, FinishedAt = Start.AddSeconds(1) };

        var first = list.Update([done], Start.AddSeconds(1));
        Equal(TransferKind.Done, first.Rows.Single().Kind);
        Equal(true, first.Rows.Single().JustDone);
        Equal("a.iso", first.NewlyFinished.Single().Name);

        var later = list.Update([done], Start.AddSeconds(8.5));
        Equal(0, later.NewlyFinished.Count);
        Equal(true, later.Rows.Single().JustDone);

        var leaving = list.Update([done], Start.AddSeconds(9.2));
        Equal(true, leaving.Rows.Single().Leaving);

        Equal(0, list.Update([done], Start.AddSeconds(9.7)).Rows.Count);
    }

    private static void AllDoneTally()
    {
        var list = new FloatingTransferList(Start);
        var done = Task("a.iso", DownloadState.Completed, 2 * GB, 2 * GB) with { FinishedAt = Start.AddSeconds(1) };
        var first = list.Update([done], Start.AddSeconds(1));
        Equal(true, first.Summary.AllDone);

        var gone = list.Update([done], Start.AddSeconds(20));
        Equal(0, gone.Rows.Count);
        Equal(1, gone.Summary.FinishedCount);
        Equal(2 * GB, gone.Summary.FinishedBytes);

        var next = Task("b.iso", DownloadState.Downloading, 0, MB);
        var again = list.Update([done, next], Start.AddSeconds(30));
        Equal(false, again.Summary.AllDone);
        Equal(0, again.Summary.FinishedCount);
    }

    private static void ClearedRow()
    {
        var list = new FloatingTransferList(Start);
        var done = Task("a.iso", DownloadState.Completed, MB, MB) with { FinishedAt = Start };
        list.Update([done], Start);
        list.Hide(done.Id);
        var snapshot = list.Update([done], Start.AddSeconds(1));
        Equal(0, snapshot.Rows.Count);
        Equal(1, snapshot.Summary.FinishedCount);
    }

    private static void HideAndRestore()
    {
        var list = new FloatingTransferList(Start);
        var task = Task("a.iso", DownloadState.Paused, MB, 2 * MB);
        list.Hide(task.Id);
        Equal(0, list.Update([task], Start).Rows.Count);
        list.Restore(task.Id);
        Equal(1, list.Update([task], Start).Rows.Count);
    }

    private static void RetryWaiting()
    {
        var row = Row(Task("a.iso", DownloadState.RetryWaiting, MB, 2 * MB) with { RetryAt = Start.AddSeconds(11.4), Diagnostic = "Network: ConnectionError" });
        Equal(TransferKind.Retrying, row.Kind);
        Equal("Connection lost", row.Problem!.Title);
        Equal("Connection lost · retrying in 12 s", row.Problem.Line);
        Equal(ProblemAction.RetryNow, row.Problem.Action);
        Equal(true, row.Problem.Text.Contains("downloaded parts are kept"));

        var busy = Row(Task("b.iso", DownloadState.RetryWaiting) with { RetryAt = Start.AddSeconds(5), Diagnostic = "HTTP 429" });
        Equal("Server busy", busy.Problem!.Title);
        Equal(false, busy.Problem.Text.Contains("downloaded parts are kept"));
    }

    private static void LinkExpired()
    {
        var row = Row(Task("a.zip", DownloadState.Failed, MB, 2 * MB) with { FailureCode = "http-403" });
        Equal(TransferKind.Failed, row.Kind);
        Equal("Link expired", row.Problem!.Title);
        Equal(ProblemIcon.Link, row.Problem.Icon);
        Equal(ProblemAction.None, row.Problem.Action);
        Equal("Link expired · send it again from your browser", row.Problem.Line);

        var browser = Row(Task("b.zip", DownloadState.Failed) with { FailureCode = "http-404", Diagnostic = "HTTP 404", BrowserRequestId = Guid.NewGuid() });
        Equal("Link expired", browser.Problem!.Title);
        var plain = Row(Task("c.zip", DownloadState.Failed) with { FailureCode = "http-404", Diagnostic = "HTTP 404" });
        Equal("File unavailable", plain.Problem!.Title);
    }

    private static void DiskFull()
    {
        var row = Row(Task("a.mkv", DownloadState.Failed, GB, 3 * GB) with { FailureCode = "disk-full" });
        Equal("Not enough space", row.Problem!.Title);
        Equal("Disk full · D: needs 2.00 GB more", row.Problem.Line);
        Equal(ProblemAction.Retry, row.Problem.Action);

        var unknown = Row(Task("b.mkv", DownloadState.Failed) with { FailureCode = "disk-full" });
        Equal("Disk full · free up space on D:", unknown.Problem!.Line);
    }

    private static void OtherFailures()
    {
        var protectedMedia = Row(Task("a.mp4", DownloadState.Failed) with { FailureCode = "protected-media" });
        Equal(ProblemAction.None, protectedMedia.Problem!.Action);

        var restart = Row(Task("b.mp4", DownloadState.Failed) with { FailureCode = "integrity" });
        Equal(ProblemAction.Restart, restart.Problem!.Action);
        Equal("Verification failed", restart.Problem.Title);

        var network = Row(Task("c.mp4", DownloadState.Failed) with { FailureCode = "network" });
        Equal("Connection lost", network.Problem!.Title);
        Equal(ProblemAction.RetryNow, network.Problem.Action);
    }

    private static void SummaryCounts()
    {
        var summary = Once(
            Task("a", DownloadState.Downloading, 0, MB) with { BytesPerSecond = 2 * MB },
            Task("b", DownloadState.Starting) with { BytesPerSecond = MB },
            Task("c", DownloadState.Queued),
            Task("d", DownloadState.Failed) with { FailureCode = "network" },
            Task("e", DownloadState.Paused)).Summary;
        Equal(2, summary.Active);
        Equal(1, summary.Queued);
        Equal(1, summary.Attention);
        Equal(3.0 * MB, summary.BytesPerSecond);
    }

    private static void SpeedHistory()
    {
        var list = new FloatingTransferList(Start);
        var task = Task("a", DownloadState.Downloading, 0, MB);
        TransferRow row = null!;
        for (var i = 1; i <= 70; i++)
            row = list.Update([task with { BytesPerSecond = i }], Start.AddSeconds(i * 0.5)).Rows.Single();
        Equal(60, row.History.Count);
        Equal(11.0, row.History[0]);
        Equal(70.0, row.History[^1]);
    }

    private static void RemoveKeepsTally()
    {
        var list = new FloatingTransferList(Start);
        var done = Task("a.iso", DownloadState.Completed, MB, MB) with { FinishedAt = Start };
        var paused = Task("b.iso", DownloadState.Paused, 0, MB);
        list.Update([done, paused], Start);
        list.Hide(paused.Id);
        list.Update([done, paused], Start.AddSeconds(1));
        var snapshot = list.Update([done, paused], Start.AddSeconds(2));
        Equal(1, snapshot.Summary.FinishedCount);
        Equal(true, snapshot.Summary.AllDone);
    }

    private static void Units()
    {
        Equal("840 MB", TransferText.Size(840 * MB));
        Equal("1.20 GB", TransferText.Size((long)(1.2 * GB)));
        Equal("12 KB", TransferText.Size(12 * 1024));
        Equal("340 KB/s", TransferText.Speed(340 * 1024));
        Equal("0.0 MB/s", TransferText.Speed(0));
    }
}
