using Syphon.App.Floating;
using Syphon.Core;
using Syphon.Engine;

namespace Syphon.App.Tests;

/// <summary>Made-up downloads that move on their own. Nothing is fetched or written.</summary>
internal sealed class SampleSource : IFloatingSource
{
    private const long GB = 1024L * 1024 * 1024;
    private const double MB = 1024 * 1024;
    private readonly List<StoredDownload> tasks = [];
    private int step;

    public List<string> Calls { get; } = [];

    public SampleSource()
    {
        Add("ancient_hymnal.iso", DownloadState.Downloading, 3.75, 6.81);
        Add("field-recordings-2026.zip", DownloadState.Failed, 0.24, 1.20, t => t with { FailureCode = "http-403" });
        Add("lecture-04-signals.mp4", DownloadState.Downloading, 0.55, 0.82);
        Add("season-02-episode-07.mkv", DownloadState.Queued, 0, 2.40);
    }

    private void Add(string name, DownloadState state, double done, double size, Func<StoredDownload, StoredDownload>? change = null)
    {
        var task = new StoredDownload
        {
            Url = "https://example.test/" + name,
            Destination = @"D:\Downloads\" + name,
            PartPath = @"D:\Downloads\." + name + ".syphon-part",
            State = state,
            Received = (long)(done * GB),
            Committed = (long)(done * GB),
            Total = (long)(size * GB),
        };
        tasks.Add(change?.Invoke(task) ?? task);
    }

    public IReadOnlyList<StoredDownload> GetTasks()
    {
        step++;
        for (var i = 0; i < tasks.Count; i++)
        {
            var task = tasks[i];
            if (task.State != DownloadState.Downloading)
                continue;
            var speed = (i == 0 ? 8 : 3.2) * MB * (1 + 0.32 * Math.Sin(step * 0.32 + i) + 0.08 * Math.Sin(step * 0.73 + i * 2));
            tasks[i] = task with { BytesPerSecond = speed, Received = Math.Min(task.Total!.Value - 1, task.Received + (long)(speed / 2)) };
        }
        return tasks.ToArray();
    }

    public void Set(string name, Func<StoredDownload, StoredDownload> change)
    {
        var i = tasks.FindIndex(t => t.Filename == name);
        tasks[i] = change(tasks[i]);
    }

    public void FinishAll()
    {
        for (var i = 0; i < tasks.Count; i++)
            tasks[i] = tasks[i] with
            {
                State = DownloadState.Completed, Received = tasks[i].Total!.Value, BytesPerSecond = 0,
                FinishedAt = DateTimeOffset.UtcNow, FailureCode = null
            };
    }

    private void Change(string call, Guid id, Func<StoredDownload, StoredDownload> change)
    {
        var i = tasks.FindIndex(t => t.Id == id);
        Calls.Add($"{call} {tasks[i].Filename}");
        tasks[i] = change(tasks[i]);
    }

    public Task PauseAsync(Guid id)
    {
        Change("pause", id, t => t with { State = DownloadState.Paused, BytesPerSecond = 0 });
        return Task.CompletedTask;
    }

    public void Resume(Guid id) => Change("resume", id, t => t with { State = DownloadState.Downloading });
    public void Restart(Guid id) => Change("restart", id, t => t with { State = DownloadState.Downloading, Received = 0 });
    public void RetryFailed(Guid id) => Change("retry", id, t => t with { State = DownloadState.Downloading, FailureCode = null });
    public void StartNext(Guid id) => Change("start-next", id, t => t with { State = DownloadState.Downloading });

    public Task RemoveAsync(Guid id)
    {
        Change("remove", id, t => t);
        tasks.RemoveAll(t => t.Id == id);
        return Task.CompletedTask;
    }

    public void OpenFile(string path) => Calls.Add("open " + Path.GetFileName(path));
    public void Reveal(string path) => Calls.Add("reveal " + Path.GetFileName(path));
    public void OpenDownloadsFolder() => Calls.Add("open-folder");
}
