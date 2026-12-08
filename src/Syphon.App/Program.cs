using Avalonia;
using Syphon.BrowserBridge;

namespace Syphon.App;

internal static class Program
{
    public static string[] StartupArgs { get; private set; } = [];

    [STAThread]
    public static void Main(string[] args)
    {
        StartupArgs = args;

        Mutex? singleInstance = null;
        try
        {
            var allowMultiple = args.Any(a => string.Equals(a, "--allow-multiple", StringComparison.OrdinalIgnoreCase));
            var pipeName = ResolvePipeName(args);
            if (!allowMultiple && OperatingSystem.IsWindows() && !string.IsNullOrWhiteSpace(pipeName))
            {
                singleInstance = new Mutex(initiallyOwned: true, $@"Local\Syphon.App.{pipeName}", out var createdNew);
                if (!createdNew)
                {
                    TryActivateRunningInstance(pipeName);
                    return;
                }
            }

            BuildAvaloniaApp().StartWithClassicDesktopLifetime(args);
        }
        finally
        {
            singleInstance?.Dispose();
        }
    }

    public static AppBuilder BuildAvaloniaApp() =>
        AppBuilder.Configure<App>()
            .UsePlatformDetect()
            .LogToTrace();

    private static string? ResolvePipeName(string[] args)
    {
        for (var i = 0; i < args.Length - 1; i++)
        {
            if (string.Equals(args[i], "--browser-pipe", StringComparison.OrdinalIgnoreCase) &&
                !string.IsNullOrWhiteSpace(args[i + 1]))
                return args[i + 1].Trim();
        }

        var envPipe = Environment.GetEnvironmentVariable("SYPHON_BROWSER_PIPE");
        if (!string.IsNullOrWhiteSpace(envPipe))
            return envPipe.Trim();

        return OperatingSystem.IsWindows() ? BrowserProtocol.PipeName : null;
    }

    private static void TryActivateRunningInstance(string pipeName)
    {
        try
        {
            BrowserPipeClient.SendAsync(
                pipeName,
                new BrowserRequest(1, "activate", Guid.NewGuid()),
                TimeSpan.FromSeconds(3)).GetAwaiter().GetResult();
        }
        catch
        {
            // If the running instance is still starting or shutting down, exit gracefully.
        }
    }
}
