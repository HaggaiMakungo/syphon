using Avalonia.Controls;
using Avalonia.Threading;
using Syphon.App.Windows;
using Syphon.BrowserBridge;
using Syphon.Core;
using Syphon.Engine;

namespace Syphon.App.Services;

/// <summary>Hosts the named-pipe server for Chrome and Edge native messaging handoffs.</summary>
public sealed class BrowserIntegrationService : IAsyncDisposable
{
    private static readonly TimeSpan DuplicatePromptTimeout = TimeSpan.FromSeconds(12);

    private readonly EngineHost engine;
    private readonly MainWindow mainWindow;
    private readonly Task engineReadyTask;
    private readonly SemaphoreSlim submissions = new(1, 1);
    private readonly List<Window> activePrompts = [];
    private readonly BrowserPipeServer? server;

    public bool IsListening { get; }
    public string? PipeName { get; }
    public string StatusText { get; }

    public BrowserIntegrationService(
        EngineHost engine,
        MainWindow mainWindow,
        Task engineReadyTask,
        string? pipeNameOverride = null)
    {
        this.engine = engine;
        this.mainWindow = mainWindow;
        this.engineReadyTask = engineReadyTask;

        PipeName = ResolvePipeName(pipeNameOverride);
        if (string.IsNullOrWhiteSpace(PipeName))
        {
            StatusText = "Browser pipe: inactive on this platform.";
            return;
        }

        try
        {
            server = new BrowserPipeServer(PipeName, HandleRequestAsync);
            IsListening = true;
            StatusText = "Browser pipe: listening for Chrome & Edge";
        }
        catch (Exception ex)
        {
            IsListening = false;
            StatusText = $"Browser pipe unavailable: {ex.Message}";
        }
    }

    public void CloseActivePrompts()
    {
        foreach (var window in activePrompts.ToArray())
        {
            if (window.IsVisible)
                window.Close();
        }
    }

    private static string? ResolvePipeName(string? pipeNameOverride)
    {
        if (!string.IsNullOrWhiteSpace(pipeNameOverride))
            return pipeNameOverride.Trim();

        var envPipe = Environment.GetEnvironmentVariable("SYPHON_BROWSER_PIPE");
        if (!string.IsNullOrWhiteSpace(envPipe))
            return envPipe.Trim();

        return OperatingSystem.IsWindows() ? BrowserProtocol.PipeName : null;
    }

    private async Task<BrowserReply> HandleRequestAsync(BrowserRequest request, CancellationToken ct)
    {
        var id = request.RequestId;
        await engineReadyTask.WaitAsync(ct).ConfigureAwait(false);

        var coordinator = engine.Coordinator;
        if (coordinator is null)
            return new BrowserReply(1, id, "unavailable", null, engine.StartupError ?? "Syphon download engine is not ready.");

        if (request.Action == "ping")
            return new BrowserReply(1, id, "ready", null, "Syphon is ready.");

        if (request.Action == "activate")
        {
            Dispatcher.UIThread.Post(mainWindow.RestoreFromTray);
            return new BrowserReply(1, id, "ready", null, "Syphon is ready.");
        }

        if (coordinator.BrowserStatus(id) is { } existing)
            return BrowserReceipt(id, existing);

        if (request.Action == "status")
            return new BrowserReply(1, id, "not_found", null, "No download was accepted for this request.");

        if (request.Action == "media-inspect")
            return await HandleMediaInspectAsync(coordinator, request, ct).ConfigureAwait(false);

        if (request.Action == "download")
            return await HandleDownloadAsync(coordinator, request, ct).ConfigureAwait(false);

        return new BrowserReply(1, id, "rejected", null, "This browser action is not supported.");
    }

    private static async Task<BrowserReply> HandleMediaInspectAsync(
        DownloadCoordinator coordinator,
        BrowserRequest request,
        CancellationToken ct)
    {
        var id = request.RequestId;
        try
        {
            var source = new Uri(request.Url!);
            var info = request.Context is null
                ? await MediaTools.InspectAsync(source, ct).ConfigureAwait(false)
                : await YoutubeTools.InspectWithContextAsync(PageVideoTools.CanonicalUrl(source), request.Context, ct).ConfigureAwait(false);

            if (request.Context is null && info.Qualities.Any(choice => choice.ResolveAtDownload))
            {
                try
                {
                    info = await MediaTools.InspectAsync(source, ct, boundedProbe: true, fast: false).ConfigureAwait(false);
                }
                catch (IOException)
                {
                    // Keep advertised qualities when stream indexes cannot be prepared.
                }
            }

            if (request.Context is null)
                coordinator.RememberMediaInspection(id, source, info);

            return new BrowserReply(1, id, "ready", null, info.Message, Media: info);
        }
        catch (Exception ex) when (ex is IOException or HttpRequestException or ArgumentException or System.Xml.XmlException or System.Text.Json.JsonException)
        {
            return new BrowserReply(1, id, "rejected", null, ex is IOException ? ex.Message : "This media source could not be inspected.");
        }
    }

    private async Task<BrowserReply> HandleDownloadAsync(
        DownloadCoordinator coordinator,
        BrowserRequest request,
        CancellationToken ct)
    {
        var id = request.RequestId;
        if (!Uri.TryCreate(request.Url, UriKind.Absolute, out var url) ||
            url.Scheme is not ("http" or "https") || url.UserInfo.Length > 0)
            return new BrowserReply(1, id, "rejected", null, "This browser link is not a valid HTTP(S) download URL.");

        if (request.ShowOptions)
            return await HandleShowOptionsDownloadAsync(request, ct).ConfigureAwait(false);

        var isVideo = request.Format is not null || PageVideoTools.IsKnownVideoPage(url);
        var browserFilename = isVideo || request.SuggestedFilename is null
            ? null
            : DownloadCoordinator.NormalizeSuggestedFilename(request.SuggestedFilename);

        var folder = engine.EffectiveDownloadFolder;
        var destination = isVideo
            ? ""
            : Path.Combine(folder, browserFilename ?? DownloadCoordinator.SuggestedBrowserFilename(url, null, request.Title, null, null));

        DuplicateMatch? duplicate = null;
        if (!isVideo)
        {
            await submissions.WaitAsync(ct).ConfigureAwait(false);
            try { duplicate = engine.FindDuplicate(url, destination); }
            finally { submissions.Release(); }
        }

        DuplicateResolution? resolution = null;
        var timedOut = false;
        if (duplicate is not null)
        {
            resolution = TryPreferenceResolution(duplicate);
            if (resolution is null)
            {
                using var promptCts = CancellationTokenSource.CreateLinkedTokenSource(ct);
                promptCts.CancelAfter(DuplicatePromptTimeout);
                (resolution, timedOut) = await PromptDuplicateAsync(duplicate, destination, promptCts.Token).ConfigureAwait(false);
                if (resolution == DuplicateResolution.Cancel)
                {
                    return new BrowserReply(
                        1,
                        id,
                        "cancelled",
                        null,
                        timedOut ? "Duplicate prompt timed out. Retry from the extension or Syphon." : "Download cancelled.");
                }
            }
        }

        await submissions.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            if (!isVideo && resolution is DuplicateResolution.UseExisting or DuplicateResolution.ReplaceExisting)
            {
                duplicate = engine.FindDuplicate(url, destination) ?? duplicate;
                if (duplicate is not null)
                {
                    if (resolution == DuplicateResolution.UseExisting)
                    {
                        if (duplicate.ExistingTask is { } exTask)
                        {
                            var reused = coordinator.UseExistingBrowserDownload(
                                id,
                                exTask.Id,
                                url,
                                request.Format,
                                request.VideoStream,
                                request.AudioStream,
                                request.YoutubeFormat,
                                request.QualityHeight,
                                request.Context);
                            if (exTask.State is DownloadState.Paused or DownloadState.Failed)
                            {
                                try { coordinator.Resume(exTask.Id); }
                                catch { /* Keep task state if resume fails transiently */ }
                            }
                            mainWindow.NotifyEngineReady();
                            return BrowserReceipt(id, reused);
                        }

                        return new BrowserReply(1, id, "cancelled", null, "Existing file was kept on disk.");
                    }

                    if (resolution == DuplicateResolution.ReplaceExisting)
                    {
                        var targetDir = Path.GetDirectoryName(duplicate.Destination) ?? folder;
                        var stagedName = Path.GetFileName(engine.NextNumberedDestination(
                            duplicate.Destination,
                            alwaysNumber: true,
                            maxFilenameLength: 120));
                        var replacement = coordinator.AcceptBrowserDownload(
                            id,
                            url,
                            targetDir,
                            filename: DownloadCoordinator.NormalizeSuggestedFilename(stagedName),
                            startImmediately: false,
                            singleConnection: engine.Preferences.PreferSingleConnection,
                            context: request.Context,
                            resolveFilenameFromResponse: false);

                        if (!string.IsNullOrWhiteSpace(request.SourcePage))
                            coordinator.SetSourcePage(replacement.TaskId, request.SourcePage);

                        coordinator.ConfigureDuplicateReplacement(replacement.TaskId, duplicate.Destination, duplicate.ExistingTask?.Id);
                        coordinator.Resume(replacement.TaskId);
                        mainWindow.NotifyEngineReady();
                        return BrowserReceipt(id, replacement with { Task = coordinator.Get(replacement.TaskId) });
                    }
                }
            }

            var accepted = coordinator.AcceptBrowserDownload(
                id,
                url,
                folder,
                mediaFormat: request.Format,
                videoStream: request.VideoStream,
                audioStream: request.AudioStream,
                youtubeFormat: request.YoutubeFormat,
                title: request.Title,
                filename: browserFilename,
                startImmediately: true,
                singleConnection: engine.Preferences.PreferSingleConnection,
                context: request.Context,
                qualityHeight: request.QualityHeight,
                categorize: false,
                inspectionId: request.InspectionId,
                resolveFilenameFromResponse: browserFilename is null && !isVideo);

            if (!string.IsNullOrWhiteSpace(request.SourcePage))
                coordinator.SetSourcePage(accepted.TaskId, request.SourcePage);

            mainWindow.NotifyEngineReady();
            return BrowserReceipt(id, accepted);
        }
        catch (Exception ex) when (ex is ArgumentException or IOException or InvalidOperationException or UnauthorizedAccessException)
        {
            return new BrowserReply(1, id, "rejected", null, ex.Message);
        }
        finally
        {
            submissions.Release();
        }
    }

    private DuplicateResolution? TryPreferenceResolution(DuplicateMatch duplicate)
    {
        var pref = engine.Preferences.DuplicateAction;
        if (pref == "existing" && (duplicate.ExistingTask is not null || duplicate.FileExistsOnDisk))
            return DuplicateResolution.UseExisting;
        if (pref == "numbered")
            return DuplicateResolution.SaveNumbered;
        if (pref == "replace" && duplicate.CanReplace)
            return DuplicateResolution.ReplaceExisting;
        return null;
    }

    private async Task<BrowserReply> HandleShowOptionsDownloadAsync(BrowserRequest request, CancellationToken ct)
    {
        return await Dispatcher.UIThread.InvokeAsync(async () =>
        {
            mainWindow.RestoreFromTray();
            var dialog = new AddDownloadDialog(engine);
            dialog.PrefillFromBrowser(request);
            activePrompts.Add(dialog);

            using var reg = ct.Register(() => Dispatcher.UIThread.Post(() =>
            {
                if (dialog.IsVisible)
                    dialog.Close(false);
            }));

            try
            {
                if (mainWindow.IsVisible)
                {
                    await dialog.ShowDialog<bool>(mainWindow);
                }
                else
                {
                    var closed = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
                    dialog.WindowStartupLocation = WindowStartupLocation.CenterScreen;
                    dialog.Closed += (_, _) => closed.TrySetResult();
                    dialog.Show();
                    await closed.Task;
                }
            }
            finally
            {
                activePrompts.Remove(dialog);
            }

            mainWindow.NotifyEngineReady();

            if (dialog.Accepted && dialog.BrowserAcceptance is { } acc)
                return BrowserReceipt(request.RequestId, acc);

            if (dialog.Accepted)
                return new BrowserReply(1, request.RequestId, "cancelled", null, "Existing file was kept on disk.");

            return new BrowserReply(1, request.RequestId, "cancelled", null, "Download cancelled.");
        }).ConfigureAwait(false);
    }

    private async Task<(DuplicateResolution Resolution, bool TimedOut)> PromptDuplicateAsync(
        DuplicateMatch duplicate,
        string requestedDestination,
        CancellationToken promptCt)
    {
        return await Dispatcher.UIThread.InvokeAsync(async () =>
        {
            var numberedPreview = Path.GetFileName(engine.NextNumberedDestination(requestedDestination, alwaysNumber: true));
            var prompt = new DuplicateDownloadDialog(duplicate, numberedPreview);
            activePrompts.Add(prompt);

            var timedOut = false;
            using var reg = promptCt.Register(() =>
            {
                timedOut = true;
                Dispatcher.UIThread.Post(() =>
                {
                    if (prompt.IsVisible)
                        prompt.Close(DuplicateResolution.Cancel);
                });
            });

            try
            {
                if (mainWindow.IsVisible)
                {
                    await prompt.ShowDialog(mainWindow);
                }
                else
                {
                    var closed = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
                    prompt.WindowStartupLocation = WindowStartupLocation.CenterScreen;
                    prompt.Closed += (_, _) => closed.TrySetResult();
                    prompt.Show();
                    await closed.Task;
                }
            }
            finally
            {
                activePrompts.Remove(prompt);
            }

            var resolution = timedOut ? DuplicateResolution.Cancel : prompt.Resolution;
            if (!timedOut && prompt.RememberChoice && resolution is DuplicateResolution.UseExisting or DuplicateResolution.SaveNumbered or DuplicateResolution.ReplaceExisting)
            {
                var savedPref = resolution switch
                {
                    DuplicateResolution.UseExisting => "existing",
                    DuplicateResolution.SaveNumbered => "numbered",
                    DuplicateResolution.ReplaceExisting => "replace",
                    _ => ""
                };
                engine.ApplyPreferences(engine.Preferences with { DuplicateAction = savedPref });
            }

            return (resolution, timedOut);
        }).ConfigureAwait(false);
    }

    private static BrowserReply BrowserReceipt(Guid id, BrowserAcceptance accepted) => new(
        1,
        id,
        accepted.Removed ? "removed" : "accepted",
        accepted.TaskId,
        accepted.Removed ? "The download was removed." : "Added to Syphon.",
        accepted.Task?.State.ToString());

    public async ValueTask DisposeAsync()
    {
        if (server is not null)
            await server.DisposeAsync().ConfigureAwait(false);
        submissions.Dispose();
    }
}
