using Syphon.App.Services;
using Syphon.Engine;

namespace Syphon.App.Floating;

/// <summary>Everything the floating window can ask of the downloader, so it can also run on sample data.</summary>
public interface IFloatingSource
{
    IReadOnlyList<StoredDownload> GetTasks();
    Task PauseAsync(Guid id);
    void Resume(Guid id);
    void Restart(Guid id);
    void RetryFailed(Guid id);
    void StartNext(Guid id);
    Task RemoveAsync(Guid id);
    void OpenFile(string path);
    void Reveal(string path);
    void OpenDownloadsFolder();
}

public sealed class EngineFloatingSource(EngineHost engine) : IFloatingSource
{
    private DownloadCoordinator Coordinator =>
        engine.Coordinator ?? throw new InvalidOperationException(engine.StartupError ?? "Download engine is not ready yet.");

    public IReadOnlyList<StoredDownload> GetTasks() => engine.Coordinator?.GetTasks() ?? [];
    public Task PauseAsync(Guid id) => Coordinator.PauseAsync(id);
    public void Resume(Guid id) => Coordinator.Resume(id);
    public void Restart(Guid id) => Coordinator.Restart(id);
    public void RetryFailed(Guid id) => Coordinator.RetryFailed(id);

    // The engine has no "start now": a queued item can only jump to the front of the queue.
    public void StartNext(Guid id)
    {
        Coordinator.SetPriority(id, 1);
        Coordinator.Resume(id);
    }

    // The unfinished data stays on disk.
    public Task RemoveAsync(Guid id) => Coordinator.RemoveAsync(id, deletePartial: false);
    public void OpenFile(string path) => engine.OpenFile(path);
    public void Reveal(string path) => engine.RevealInFolder(path);
    public void OpenDownloadsFolder() => engine.RevealInFolder(engine.EffectiveDownloadFolder);
}
