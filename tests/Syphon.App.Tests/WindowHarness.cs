using Syphon.Engine;
using System.Diagnostics;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Markup.Xaml.Styling;
using Avalonia.Media.Imaging;
using Avalonia.Styling;
using Avalonia.Themes.Fluent;
using Avalonia.Threading;
using Avalonia.VisualTree;
using Syphon.App.Floating;
using Syphon.App.Services;
using Syphon.App.Windows;
using Syphon.Core;
using Syphon.TestServer;

namespace Syphon.App.Tests;

internal static class WindowHarness
{
    private static int failures;

    private sealed class HarnessApp : Application
    {
        public override void Initialize()
        {
            RequestedThemeVariant = ThemeVariant.Dark;
            Styles.Add(new FluentTheme());
            Styles.Add(new StyleInclude(new Uri("avares://Syphon/")) { Source = new Uri("avares://Syphon/Styles/ArachneTheme.axaml") });
        }
    }

    private static int RunUi(Func<Task> body)
    {
        AppBuilder.Configure<HarnessApp>().UsePlatformDetect().SetupWithoutStarting();
        using var finished = new CancellationTokenSource();
        var code = 0;
        Dispatcher.UIThread.Post(async () =>
        {
            try { await body(); code = failures == 0 ? 0 : 1; }
            catch (Exception ex) { Console.WriteLine("FAIL harness: " + ex); code = 1; }
            finally { finished.Cancel(); }
        });
        Dispatcher.UIThread.MainLoop(finished.Token);
        return code;
    }

    private static void Check(bool ok, string what)
    {
        Console.WriteLine($"{(ok ? "PASS" : "FAIL")} {what}");
        if (!ok) failures++;
    }

    private static T Find<T>(Window window, string name) where T : Control => window.FindControl<T>(name)!;

    private static void Click(Button button) => button.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));

    private static ListBoxItem Item(Window window, string name) => Find<ListBox>(window, "TransferList")
        .GetVisualDescendants().OfType<ListBoxItem>().Single(i => ((FloatingRowModel)i.DataContext!).Name == name);

    private static Button Tool(Window window, string file, string label) => Item(window, file)
        .GetVisualDescendants().OfType<Button>().Single(b => AutomationProperties.GetName(b) == label);

    private static void Select(FloatingTransfersWindow window, string name)
    {
        var list = Find<ListBox>(window, "TransferList");
        list.SelectedItem = list.Items.Cast<FloatingRowModel>().Single(r => r.Name == name);
    }

    private static async Task Save(Window window, string directory, string name)
    {
        await Task.Delay(250);
        var size = window.Bounds.Size;
        using var bitmap = new RenderTargetBitmap(new PixelSize((int)Math.Ceiling(size.Width), (int)Math.Ceiling(size.Height)), new Vector(96, 96));
        bitmap.Render(window);
        bitmap.Save(Path.Combine(directory, name + ".png"));
    }

    public static int Check(string directory) => RunUi(async () =>
    {
        Directory.CreateDirectory(directory);
        var source = new SampleSource();
        var window = new FloatingTransfersWindow(source);
        window.Show();
        for (var i = 0; i < 70; i++) window.Refresh();
        await Task.Delay(300);

        var shell = Find<Border>(window, "Shell");
        Check(Math.Abs(shell.Bounds.Width - 470) < 1 && Math.Abs(shell.Bounds.Height - 300) < 1, $"shell is 470x300 ({shell.Bounds.Size})");
        Check(Find<ListBox>(window, "TransferList").ItemCount == 4, "four transfers listed");
        await Save(window, directory, "1-running");

        var listBox = Find<ListBox>(window, "TransferList");
        Item(window, "ancient_hymnal.iso").Focus(NavigationMethod.Tab);
        Item(window, "ancient_hymnal.iso").RaiseEvent(new KeyEventArgs { RoutedEvent = InputElement.KeyDownEvent, Key = Key.Down });
        await Task.Delay(100);
        Check(((FloatingRowModel)listBox.SelectedItem!).Name == "field-recordings-2026.zip", "arrow key moves the selection");
        window.Refresh();
        await Task.Delay(100);
        Check(Item(window, "field-recordings-2026.zip").IsFocused, "keyboard focus survives a refresh");
        var next = KeyboardNavigationHandler.GetNext(Item(window, "field-recordings-2026.zip"), NavigationDirection.Next) as Button;
        Check(next is not null && AutomationProperties.GetName(next) == "Show in folder", "Tab reaches the row tools");
        Select(window, "ancient_hymnal.iso");
        await Task.Delay(100);

        Click(Tool(window, "ancient_hymnal.iso", "Pause"));
        await Task.Delay(100);
        Check(source.Calls.Contains("pause ancient_hymnal.iso"), "row pause button pauses");
        Check(Find<TextBlock>(window, "Headline").Text == "Paused", "headline shows Paused");
        await Save(window, directory, "2-paused");
        Click(Tool(window, "ancient_hymnal.iso", "Resume"));
        await Task.Delay(100);
        Check(source.Calls.Contains("resume ancient_hymnal.iso"), "row resume button resumes");

        Select(window, "field-recordings-2026.zip");
        await Task.Delay(100);
        Check(Find<Border>(window, "Reason").IsVisible && Find<TextBlock>(window, "ReasonTitle").Text == "Link expired", "expired link opens the reason panel");
        Check(!Find<Button>(window, "ReasonRetry").IsVisible, "expired link offers no retry");
        await Save(window, directory, "3-link-expired");

        source.Set("lecture-04-signals.mp4", t => t with { State = DownloadState.RetryWaiting, RetryAt = DateTimeOffset.UtcNow.AddSeconds(14), BytesPerSecond = 0, Diagnostic = "Network: ConnectionError" });
        window.Refresh();
        Select(window, "lecture-04-signals.mp4");
        await Task.Delay(100);
        await Save(window, directory, "4-connection-lost");
        Click(Find<Button>(window, "ReasonRetry"));
        await Task.Delay(100);
        Check(source.Calls.Contains("pause lecture-04-signals.mp4") && source.Calls.Contains("resume lecture-04-signals.mp4"), "retry now restarts the waiting download");

        source.Set("lecture-04-signals.mp4", t => t with { State = DownloadState.Failed, FailureCode = "disk-full" });
        window.Refresh();
        await Task.Delay(100);
        await Save(window, directory, "5-disk-full");

        Select(window, "season-02-episode-07.mkv");
        await Task.Delay(100);
        Click(Tool(window, "season-02-episode-07.mkv", "Remove"));
        await Task.Delay(300);
        Check(Find<ListBox>(window, "TransferList").ItemCount == 3, "removed row leaves the list");
        Check(!source.Calls.Contains("remove season-02-episode-07.mkv"), "nothing is removed while Undo is offered");
        await Save(window, directory, "6-undo");
        Click(Find<Button>(window, "ToastButton"));
        await Task.Delay(100);
        Check(Find<ListBox>(window, "TransferList").ItemCount == 4, "undo brings the row back");

        Click(Tool(window, "season-02-episode-07.mkv", "Remove"));
        await Task.Delay(4600);
        Check(source.Calls.Contains("remove season-02-episode-07.mkv"), "removal happens after four seconds");

        var collapse = Find<Button>(window, "CollapseButton");
        Click(collapse);
        window.Refresh();
        await Task.Delay(200);
        Check(shell.Bounds.Height == 120, $"collapsed height is 120 ({shell.Bounds.Height})");
        Check(Find<TextBlock>(window, "MiniAttention").Text == "2 need attention", "strip counts problems");
        await Save(window, directory, "7-collapsed");
        Click(collapse);

        source.FinishAll();
        window.Refresh();
        await Task.Delay(200);
        await Save(window, directory, "8-just-finished");
        var watch = Stopwatch.StartNew();
        while (!Find<StackPanel>(window, "Empty").IsVisible && watch.Elapsed < TimeSpan.FromSeconds(12))
            await Task.Delay(200);
        Check(Find<TextBlock>(window, "EmptyTitle").Text == "All transfers finished", "finished rows fade to the all-done screen");
        await Save(window, directory, "9-all-done");
        Click(collapse);
        await Task.Delay(200);
        Check(Find<TextBlock>(window, "MiniTotal").Text == "All done" && !Find<StackPanel>(window, "Empty").IsVisible, "collapsed strip says All done");
        await Save(window, directory, "10-all-done-collapsed");

        window.Close();
        Check(!window.IsVisible, "close hides the window");
        window.AllowClose = true;
        window.Close();
    });

    public static int Live(string directory) => RunUi(async () =>
    {
        Directory.CreateDirectory(directory);
        var root = Path.Combine(Path.GetTempPath(), "Syphon.App.Live", Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(root);
        // Keeps this run away from the real download history.
        Environment.SetEnvironmentVariable("SYPHON_DATA_DIR", Path.Combine(root, "data"));
        await using var server = await FixtureServer.StartAsync();
        await using var engine = new EngineHost();
        await engine.InitializeAsync();
        Check(engine.DataDirectory.StartsWith(root, StringComparison.OrdinalIgnoreCase), "engine uses a temporary data folder");

        var window = new FloatingTransfersWindow(engine);
        window.Show();

        Uri At(string path) => new(server.BaseAddress, path);
        var slow = engine.AddDownload(At("/slow?size=40000000"), Path.Combine(root, "slow.bin"), singleConnection: true);
        engine.AddDownload(At("/status/403"), Path.Combine(root, "refused.bin"), singleConnection: true);
        engine.AddDownload(At("/file?size=1000000"), Path.Combine(root, "quick.bin"), singleConnection: true);

        async Task<bool> Until(Func<bool> condition)
        {
            var watch = Stopwatch.StartNew();
            while (!condition() && watch.Elapsed < TimeSpan.FromSeconds(20))
                await Task.Delay(100);
            return condition();
        }
        FloatingRowModel? Row(string name) => Find<ListBox>(window, "TransferList").Items.Cast<FloatingRowModel>().FirstOrDefault(r => r.Name == name);

        Check(await Until(() => Row("quick.bin")?.IsDone == true), "a real download finishes and shows as done");
        Check(await Until(() => Row("refused.bin")?.Row.Problem?.Title == "Link expired"), "a real HTTP 403 shows Link expired");
        Check(await Until(() => Row("slow.bin")?.Row.History.Max() > 0), "a real download reports speed");
        Select(window, "slow.bin");
        await Task.Delay(1500);
        await Save(window, directory, "live-1-running");

        await Task.Delay(200);
        Click(Tool(window, "slow.bin", "Pause"));
        Check(await Until(() => engine.Coordinator!.Get(slow.Id).State == DownloadState.Paused), "pause reaches the engine");
        window.Refresh();
        await Task.Delay(100);
        var label = Row("slow.bin")!.PrimaryLabel;
        Click(Tool(window, "slow.bin", label));
        // This server ignores ranges, so the engine rightly refuses to continue the partial file.
        Check(await Until(() => Row("slow.bin")?.PrimaryLabel == "Restart"), $"'{label}' reaches the engine, which asks for a restart");
        Select(window, "slow.bin");
        await Task.Delay(200);
        Check(Find<Border>(window, "Reason").IsVisible && Find<Button>(window, "ReasonRetry").IsVisible, "the panel offers the restart");
        await Save(window, directory, "live-2-restart");
        Click(Find<Button>(window, "ReasonRetry"));
        Check(await Until(() => engine.Coordinator!.Get(slow.Id).State is DownloadState.Starting or DownloadState.Downloading), "Restart downloads it again");

        Select(window, "refused.bin");
        await Task.Delay(100);
        await Save(window, directory, "live-3-refused");
        Click(Tool(window, "refused.bin", "Remove"));
        Check(await Until(() => engine.Coordinator!.GetTasks().All(t => t.Filename != "refused.bin")), "remove reaches the engine after the undo window");

        window.AllowClose = true;
        window.Close();
    });

    public static int MainWindowShots(string directory) => RunUi(async () =>
    {
        Directory.CreateDirectory(directory);
        var root = Path.Combine(Path.GetTempPath(), "Syphon.App.Main", Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(root);
        Environment.SetEnvironmentVariable("SYPHON_DATA_DIR", Path.Combine(root, "data"));
        await using var server = await FixtureServer.StartAsync();
        await using var engine = new EngineHost();
        await engine.InitializeAsync();
        Check(engine.DataDirectory.StartsWith(root, StringComparison.OrdinalIgnoreCase), "engine uses a temporary data folder");

        var window = new Syphon.App.Windows.MainWindow(engine);
        window.Show();
        window.Width = int.TryParse(Environment.GetEnvironmentVariable("SYPHON_SHOT_W"), out var w) ? w : 800;
        window.Height = int.TryParse(Environment.GetEnvironmentVariable("SYPHON_SHOT_H"), out var h) ? h : 540;
        await Task.Delay(400);
        await Save(window, directory, "main-0-empty");

        Uri At(string path) => new(server.BaseAddress, path);
        engine.AddDownload(At("/slow?size=40000000"), Path.Combine(root, "ancient_hymnal.iso"), singleConnection: true);
        engine.AddDownload(At("/slow?size=20000000"), Path.Combine(root, "design-kit-v4.fig"), singleConnection: true);
        engine.AddDownload(At("/status/403"), Path.Combine(root, "field-recordings-2026.zip"), singleConnection: true);
        engine.AddDownload(At("/file?size=1000000"), Path.Combine(root, "quick.bin"), singleConnection: true);
        await Task.Delay(2500);
        window.NotifyEngineReady();
        await Task.Delay(600);
        await Save(window, directory, "main-1-downloads");

        Click(Find<Button>(window, "NavSettings"));
        await Task.Delay(300);
        await Save(window, directory, "main-2-settings");
        if (window.FindControl<Syphon.App.Views.SettingsView>("SettingsPage")?.FindControl<ComboBox>("DuplicateActionBox") is { } box)
        {
            box.IsDropDownOpen = true;
            await Save(window, directory, "main-2b-dropdown");
            box.IsDropDownOpen = false;
        }
        Click(Find<Button>(window, "NavHelp"));
        await Task.Delay(300);
        await Save(window, directory, "main-3-help");

        window.ForceQuit();
    });

    public static int DialogShots(string directory) => RunUi(async () =>
    {
        Directory.CreateDirectory(directory);
        var root = Path.Combine(Path.GetTempPath(), "Syphon.App.Dialogs", Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(root);
        Environment.SetEnvironmentVariable("SYPHON_DATA_DIR", Path.Combine(root, "data"));
        await using var engine = new EngineHost();
        await engine.InitializeAsync();

        async Task Shot(Window dialog, string name)
        {
            dialog.Show();
            await Task.Delay(400);
            await Save(dialog, directory, name);
            dialog.Close();
        }

        await Shot(new Syphon.App.Windows.ConfirmDialog("Remove download", "Remove ancient_hymnal.iso?", "It stops downloading and leaves your list.", "Remove", "Also delete the file from disk", true), "dlg-confirm");
        await Shot(new Syphon.App.Windows.AddDownloadDialog(engine), "dlg-add-empty");
        await Shot(new Syphon.App.Windows.AddDownloadDialog(engine, "https://example.com/files/design-kit-v4.fig"), "dlg-add-link");
        await Shot(new Syphon.App.Windows.BrowserConnectionDialog(engine), "dlg-browser");
        await Shot(new Syphon.App.Windows.DuplicateDownloadDialog(new DuplicateMatch(Path.Combine(root, "design-kit-v4.fig"), new StoredDownload { Url = "https://example.com/a", Destination = Path.Combine(root, "design-kit-v4.fig"), PartPath = "x", Total = 19_070_000, Received = 11_000_000, State = DownloadState.Paused }, false, true), "design-kit-v4 (2).fig"), "dlg-duplicate");
        await Shot(new Syphon.App.Windows.CompletionDialog(engine, new StoredDownload { Url = "https://example.com/a.iso", Destination = Path.Combine(root, "ancient_hymnal.iso"), PartPath = "x.part", Total = 38_150_000, Received = 38_150_000, State = DownloadState.Completed }), "dlg-complete");
    });

    public static int SpotifyShots(string directory, string link) => RunUi(async () =>
    {
        Directory.CreateDirectory(directory);
        var root = Path.Combine(Path.GetTempPath(), "Syphon.App.Spotify", Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(root);
        Environment.SetEnvironmentVariable("SYPHON_DATA_DIR", Path.Combine(root, "data"));
        await using var engine = new EngineHost();
        await engine.InitializeAsync();

        var dialog = new Syphon.App.Windows.AddDownloadDialog(engine, link);
        dialog.Show();
        await Task.Delay(600);
        await Save(dialog, directory, "spotify-1-detected");
        var load = dialog.FindControl<Button>("LoadCollectionButton");
        Console.WriteLine($"load button: {(load is null ? "missing" : load.IsEnabled ? "enabled" : "disabled")}");
        load?.RaiseEvent(new Avalonia.Interactivity.RoutedEventArgs(Button.ClickEvent));
        for (var i = 0; i < 40; i++)
        {
            await Task.Delay(500);
            if (load is { IsEnabled: true }) break;
        }
        await Task.Delay(500);
        Console.WriteLine($"status: {dialog.FindControl<TextBlock>("CollectionStatusText")?.Text}");
        Console.WriteLine($"error: {dialog.FindControl<TextBlock>("ErrorText")?.Text}");
        await Save(dialog, directory, "spotify-2-loaded");
        dialog.Close();

        // Match a few tracks (read-only searches), queue them paused into the temp folder, leave the rest unmatched for review.
        var album = await Syphon.Engine.MusicMatching.ReadAlbumAsync(link, CancellationToken.None);
        var matches = new List<Syphon.Engine.MusicMatch>();
        var unmatched = new List<string>();
        for (var i = 0; i < album.Tracks.Length; i++)
        {
            if (i >= 4) { unmatched.Add(album.Tracks[i].Title); continue; }
            try
            {
                using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(90));
                var m = await Syphon.Engine.MusicMatching.FindAlbumTrackAsync(album, album.Tracks[i].Url, cts.Token);
                Console.WriteLine($"match {i + 1} {album.Tracks[i].Title}: {(m is null ? "none" : m.Video.ToString())}");
                if (m is not null) matches.Add(m); else unmatched.Add(album.Tracks[i].Title);
            }
            catch (Exception ex) { Console.WriteLine($"match {i + 1} failed: {ex.GetType().Name} {ex.Message}"); unmatched.Add(album.Tracks[i].Title); }
        }
        if (matches.Count == 0) { Console.WriteLine("no matches; stopping"); return; }
        var queued = engine.QueueSpotifyCollection(album, matches, unmatched.ToArray(), link, Path.Combine(root, "music"), "mp3", false);
        var collectionId = queued[0].SpotifyCollection!.Id;

        var window = new Syphon.App.Windows.MainWindow(engine);
        window.Show();
        window.Width = 800; window.Height = 540;
        await Task.Delay(800);
        await Save(window, directory, "spotify-3-downloads");
        var review = new Syphon.App.Windows.SpotifyReviewDialog(engine, collectionId);
        review.Show();
        await Task.Delay(25000);
        if (review.FindControl<ItemsControl>("CandidateList")?.ItemsSource is System.Collections.IEnumerable rows)
            foreach (var r in rows) Console.WriteLine(r);
        var snap = engine.GetSpotifyReviewSnapshot(collectionId);
        foreach (var it in snap!.Items.Take(3)) Console.WriteLine(it);
        await Save(review, directory, "spotify-4-review");
        review.Close();
        window.Close();
    });

    // Walks the Spotify review "Use" flow with every YouTube call faked: search, inspect and download.
    public static int SpotifyUseFlow(string directory, string link) => RunUi(async () =>
    {
        Directory.CreateDirectory(directory);
        var root = Path.Combine(Path.GetTempPath(), "Syphon.App.SpotifyUse", Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(root);
        Environment.SetEnvironmentVariable("SYPHON_DATA_DIR", Path.Combine(root, "data"));

        // A real 3 second tone, so the post-processing and tagging steps have valid audio to work on.
        var fixture = Path.Combine(root, "fixture.mp3");
        var ffmpeg = Syphon.Engine.MediaTools.FindTool("ffmpeg");
        using (var p = System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo(ffmpeg, $"-v error -f lavfi -i sine=frequency=440:duration=3 -y \"{fixture}\"") { UseShellExecute = false }))
            await p!.WaitForExitAsync();
        Check(File.Exists(fixture), "fixture audio created");

        var calls = new List<string>();
        Syphon.Engine.YoutubeTools.TestRunner = async (args, progress, token) =>
        {
            if (args.Contains("--flat-playlist"))
            {
                calls.Add("search");
                return """{"entries":[{"id":"AAAAAAAAAAA","title":"Fixture - Exact length upload","channel":"Fixture Records","duration":293},{"id":"BBBBBBBBBBB","title":"Fixture - Live version","channel":"Fixture Live","duration":256}]}""";
            }
            if (args.Contains("--print"))
            {
                calls.Add("inspect");
                return """{"id":"AAAAAAAAAAA","title":"Fixture - Exact length upload","live_status":"not_live","availability":"public","duration":293,"formats":[{"format_id":"140","vcodec":"none","acodec":"mp4a.40.2","ext":"m4a","filesize":4096},{"format_id":"18","vcodec":"avc1.42001E","acodec":"mp4a.40.2","ext":"mp4","height":360,"width":640,"filesize":8192}]}""";
            }
            calls.Add("download");
            var template = args[Array.IndexOf(args, "--output") + 1].Replace("%%", "%");
            var target = template.Replace("%(ext)s", "mp3");
            File.Copy(fixture, target, overwrite: true);
            progress?.Invoke(new FileInfo(target).Length);
            await Task.CompletedTask;
            return "";
        };
        try
        {
            await using var engine = new EngineHost();
            await engine.InitializeAsync();
            Check(engine.DataDirectory.StartsWith(root, StringComparison.OrdinalIgnoreCase), "engine uses a temporary data folder");

            var album = await Syphon.Engine.MusicMatching.ReadAlbumAsync(link, CancellationToken.None);
            var matches = new List<Syphon.Engine.MusicMatch>();
            for (var i = 0; i < 3; i++)
                matches.Add(await Syphon.Engine.MusicMatching.InspectReviewedVersionAsync(album, album.Tracks[i].Title, "https://www.youtube.com/watch?v=AAAAAAAAAAA", CancellationToken.None));
            var unmatched = album.Tracks.Skip(3).Select(t => t.Title).ToArray();
            var queued = engine.QueueSpotifyCollection(album, matches, unmatched, link, Path.Combine(root, "music"), "mp3", false);
            var collectionId = queued[0].SpotifyCollection!.Id;
            Console.WriteLine($"queued {queued.Count} matched, {unmatched.Length} to review");

            var window = new Syphon.App.Windows.MainWindow(engine);
            window.Show();
            window.Width = 800; window.Height = 540;
            var review = new Syphon.App.Windows.SpotifyReviewDialog(engine, collectionId);
            review.Show();

            Avalonia.Controls.Button? use = null;
            for (var i = 0; i < 60 && use is null; i++)
            {
                await Task.Delay(250);
                use = Avalonia.VisualTree.VisualExtensions.GetVisualDescendants(review).OfType<Button>().FirstOrDefault(b => b.Content as string == "Use");
            }
            Check(use is not null, "candidate rows with a Use button appear");
            await Task.Delay(4000); // album metadata re-renders the rows; take the final ones
            use = Avalonia.VisualTree.VisualExtensions.GetVisualDescendants(review).OfType<Button>().First(b => b.Content as string == "Use");
            await Save(review, directory, "use-1-candidates");

            var before = review.FindControl<TextBlock>("RemainingBadgeText")!.Text;
            use!.RaiseEvent(new Avalonia.Interactivity.RoutedEventArgs(Button.ClickEvent));
            for (var i = 0; i < 40; i++)
            {
                await Task.Delay(250);
                if (review.FindControl<TextBlock>("RemainingBadgeText")!.Text != before) break;
            }
            var after = review.FindControl<TextBlock>("RemainingBadgeText")!.Text;
            Console.WriteLine($"remaining before={before} after={after}; error='{review.FindControl<TextBlock>("ErrorText")?.Text}'");
            Check(after != before, "approving a candidate removes the track from the review queue");
            await Save(review, directory, "use-2-after-use");

            // Let the approved track finish downloading, then report every task.
            for (var i = 0; i < 40; i++)
            {
                await Task.Delay(500);
                if (engine.Coordinator!.GetTasks().Any(t => t.State == DownloadState.Completed)) break;
            }
            foreach (var t in engine.Coordinator!.GetTasks())
                Console.WriteLine($"task {t.SpotifyTrack?.Title}: {t.State} {t.Message}");
            Console.WriteLine("calls: " + string.Join(",", calls));
            Check(engine.Coordinator.GetTasks().Any(t => t.State == DownloadState.Completed), "approved track downloaded");
            review.Close();
            await Task.Delay(800);
            await Save(window, directory, "use-3-downloads");
            var twist = Avalonia.VisualTree.VisualExtensions.GetVisualDescendants(window).OfType<Button>().FirstOrDefault(b => b.Classes.Contains("act") && b.IsEffectivelyVisible && b.Width == 20);
            Check(twist is not null, "collection tile has a twist button");
            twist!.RaiseEvent(new Avalonia.Interactivity.RoutedEventArgs(Button.ClickEvent));
            await Task.Delay(600);
            await Save(window, directory, "use-4-expanded");
            var reviewRow = Avalonia.VisualTree.VisualExtensions.GetVisualDescendants(window).OfType<Button>().FirstOrDefault(b => b.IsEffectivelyVisible && b.Content is Grid g && g.Children.OfType<TextBlock>().Any(t => t.Text?.Contains("need review") == true));
            Check(reviewRow is not null, "expanded tile shows the need-review row");
            reviewRow!.RaiseEvent(new Avalonia.Interactivity.RoutedEventArgs(Button.ClickEvent));
            await Task.Delay(1500);
            var opened = window.OwnedWindows.OfType<Syphon.App.Windows.SpotifyReviewDialog>().FirstOrDefault();
            Check(opened is not null, "the review row opens the Spotify review dialog");
            await Save(opened!, directory, "use-5-review-from-tile");
            opened!.Close();
            window.Close();
        }
        finally { Syphon.Engine.YoutubeTools.TestRunner = null; }
    });

    public static int Demo() => RunUi(async () =>
    {
        var source = new SampleSource();
        var window = new FloatingTransfersWindow(source) { WindowStartupLocation = WindowStartupLocation.CenterScreen };
        var closed = new TaskCompletionSource();
        // The close button hides the window; in the demo that ends the run.
        window.PropertyChanged += (_, e) =>
        {
            if (e.Property == Visual.IsVisibleProperty && !window.IsVisible)
                closed.TrySetResult();
        };
        window.Show();
        await closed.Task;
    });
}
