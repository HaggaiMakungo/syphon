using System.Diagnostics;
using System.Security.Cryptography;
using System.Text;
using System.Runtime.InteropServices;

try { return await RunAsync(args); }
catch (Exception error)
{
    NativeMethods.MessageBoxW(0, error.Message, "Syphon could not start", 0x10);
    return 1;
}

static async Task<int> RunAsync(string[] args)
{

    var appDirectory = Path.TrimEndingDirectorySeparator(AppContext.BaseDirectory);
    var installRoot = Path.GetDirectoryName(appDirectory)!;
    var rootHash = SHA256.HashData(Encoding.UTF8.GetBytes(installRoot.ToUpperInvariant()));
    var pipe = "Syphon.Qt." + Convert.ToHexStringLower(rootHash)[..24];
    var background = args.Contains("--background", StringComparer.Ordinal);
    using var instance = new Mutex(false, @"Local\Syphon.Qt.Launch." + pipe, out var firstInstance);
    using var activation = new EventWaitHandle(false, EventResetMode.AutoReset, @"Local\Syphon.Qt.Activate." + pipe);
    if (!firstInstance)
    {
        if (!background)
            activation.Set();
        return 0;
    }

    using var setupClose = new EventWaitHandle(false, EventResetMode.AutoReset, @"Local\Syphon.Qt.SetupClose." + pipe);

    var data = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Syphon", "Qt");
    var dataIndex = Array.IndexOf(args, "--data");
    if (dataIndex >= 0 && dataIndex + 1 < args.Length)
        data = Path.GetFullPath(args[dataIndex + 1]);
    var token = Convert.ToHexStringLower(RandomNumberGenerator.GetBytes(32));
    var bridgeStart = StartInfo(Path.Combine(appDirectory, "Bridge.exe"), data);
    bridgeStart.RedirectStandardInput = true;
    bridgeStart.RedirectStandardOutput = true;
    bridgeStart.Environment["SYPHON_ARACHNE_TOKEN"] = token;
    bridgeStart.Environment["SYPHON_QT_BROWSER_PIPE"] = pipe;
    using var launcher = Process.GetCurrentProcess();
    bridgeStart.Environment["SYPHON_QT_LAUNCHER_ID"] = launcher.Id.ToString();
    bridgeStart.Environment["SYPHON_QT_LAUNCHER_START"] = launcher.StartTime.ToUniversalTime().Ticks.ToString();
    var runtime = Path.Combine(appDirectory, "dotnet");
    if (Directory.Exists(runtime))
    {
        bridgeStart.Environment["DOTNET_ROOT"] = runtime;
        bridgeStart.Environment["DOTNET_ROOT_X64"] = runtime;
    }
    using var bridge = Process.Start(bridgeStart)!;
    try
    {
        using var startup = new CancellationTokenSource(TimeSpan.FromSeconds(15));
        var endpoint = await bridge.StandardOutput.ReadLineAsync(startup.Token);
        if (!Uri.TryCreate(endpoint, UriKind.Absolute, out var address) || address.Scheme != "http" ||
            address.Host != "127.0.0.1" || address.Port <= 0)
            throw new InvalidOperationException("Syphon could not start its download engine. Close any older Syphon build and try again.");

        var qmlStart = StartInfo(Path.Combine(appDirectory, "qml.exe"),
            // Qt.labs.platform needs QApplication when the tray uses the Qt Widgets backend.
            "-a", "widget", "-qwindowicon", Path.Combine(appDirectory, "assets", "syphon-app.ico"),
            "-f", Path.Combine(appDirectory, "Main.qml"));
        qmlStart.Environment["QML_IMPORT_PATH"] = Path.Combine(appDirectory, "qml");
        qmlStart.Environment["QT_PLUGIN_PATH"] = appDirectory;
        if (background)
        {
            qmlStart.ArgumentList.Add("-I");
            qmlStart.ArgumentList.Add("--syphon-background");
        }
        foreach (var argument in new[] { "-I", endpoint!, "-I", token })
            qmlStart.ArgumentList.Add(argument);
        using var shell = Process.Start(qmlStart)!;
        await shell.WaitForExitAsync();
        if (shell.ExitCode != 0)
            throw new InvalidOperationException($"Syphon's window exited with code {shell.ExitCode}.");
        return 0;
    }
    finally
    {
        bridge.StandardInput.Close();
        using var shutdown = new CancellationTokenSource(TimeSpan.FromSeconds(20));
        try { await bridge.WaitForExitAsync(shutdown.Token); }
        catch (OperationCanceledException)
        {
            if (!bridge.HasExited)
                bridge.Kill(entireProcessTree: true);
            await bridge.WaitForExitAsync();
        }
    }

}

static ProcessStartInfo StartInfo(string executable, params string[] arguments)
{
    var start = new ProcessStartInfo(executable)
    {
        UseShellExecute = false,
        CreateNoWindow = true,
        WorkingDirectory = AppContext.BaseDirectory
    };
    foreach (var argument in arguments)
        start.ArgumentList.Add(argument);
    return start;
}

static class NativeMethods
{
    [DllImport("user32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    internal static extern int MessageBoxW(nint owner, string text, string title, uint flags);
}
