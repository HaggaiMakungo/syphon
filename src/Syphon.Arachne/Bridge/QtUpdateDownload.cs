using Syphon.Desktop;
using System.Diagnostics;
using System.IO.Pipes;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using Microsoft.Win32.SafeHandles;

internal sealed class QtUpdateDownload(CancellationToken stopping)
{
    private readonly object gate = new();
    private ReleaseNotice? release;
    private CancellationTokenSource? operation;
    private Snapshot status = new("idle", 0);
    private string? installerPath;
    private UpdatePackage? verifiedPackage;
    private bool installing;

    public Snapshot Status { get { lock (gate) return status; } }

    public void RememberRelease(ReleaseNotice? notice)
    {
        lock (gate) release = notice;
    }

    public bool Start(string tag)
    {
        lock (gate)
        {
            if (installing || operation is not null || release?.Tag != tag || release.Installer is not { } package)
                return false;

            var cancellation = CancellationTokenSource.CreateLinkedTokenSource(stopping);
            operation = cancellation;
            installerPath = null;
            verifiedPackage = null;
            status = new("downloading", 0);
            _ = Task.Run(() => DownloadAsync(package, cancellation));
            return true;
        }
    }

    public void Cancel()
    {
        lock (gate) operation?.Cancel();
    }

    private async Task DownloadAsync(UpdatePackage package, CancellationTokenSource cancellation)
    {
        Snapshot outcome;
        try
        {
            var cache = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Syphon", "Updates");
            var path = await BackgroundUpdater.DownloadEditionAsync(package, cache, new InlineProgress(value =>
            {
                lock (gate)
                {
                    var percent = (int)(100 * value.Received / package.Size);
                    status = new(percent == 100 ? "verifying" : "downloading", percent);
                }
            }), cancellation.Token, qt: true);
            lock (gate)
            {
                installerPath = path;
                verifiedPackage = package;
            }
            outcome = new("ready", 100);
        }
        catch (OperationCanceledException) when (cancellation.IsCancellationRequested)
        {
            outcome = new("cancelled", 0);
        }
        catch (Exception error) when (error is IOException or InvalidDataException or UnauthorizedAccessException or HttpRequestException
            or System.Security.Cryptography.CryptographicException or System.Formats.Asn1.AsnContentException)
        {
            outcome = new("failed", 0, Error: error.Message);
        }

        lock (gate)
        {
            status = outcome;
            operation = null;
            cancellation.Dispose();
        }
    }

    public async Task InstallAsync(Func<bool> queueIdle, CancellationToken token)
    {
        if (!OperatingSystem.IsWindows())
            throw new IOException("In-app installation is available on Windows.");
        string file;
        UpdatePackage package;
        lock (gate)
        {
            if (installing || status.Stage != "ready" || installerPath is null || verifiedPackage is null)
                throw new IOException("There is no verified update ready to install.");
            file = installerPath;
            package = verifiedPackage;
            installing = true;
        }
        var committed = false;
        try
        {
            if (!queueIdle())
                throw new IOException("Wait for active transfers to finish, then retry the update.");
            if (!int.TryParse(Environment.GetEnvironmentVariable("SYPHON_QT_LAUNCHER_ID"), out var launcherId) ||
                !long.TryParse(Environment.GetEnvironmentVariable("SYPHON_QT_LAUNCHER_START"), out var launcherStart))
                throw new IOException("Start this installed copy of Syphon to apply the update.");

            var app = Path.TrimEndingDirectorySeparator(AppContext.BaseDirectory);
            var root = Path.GetDirectoryName(app)!;
            if (!File.Exists(Path.Combine(root, ".syphon-install.json")) ||
                !File.Exists(Path.Combine(app, "qml.exe")))
                throw new IOException("In-app updates require an installed copy of Syphon.");
            using var launcher = Process.GetProcessById(launcherId);
            if (launcher.StartTime.ToUniversalTime().Ticks != launcherStart ||
                !string.Equals(launcher.MainModule?.FileName, Path.Combine(app, "Syphon.exe"), StringComparison.OrdinalIgnoreCase))
                throw new IOException("Syphon could not verify the installed launcher.");

            using var locked = new FileStream(file, FileMode.Open, FileAccess.Read, FileShare.Read);
            if (!Convert.ToHexString(await SHA256.HashDataAsync(locked, token)).Equals(package.Sha256, StringComparison.OrdinalIgnoreCase))
                throw new IOException("The downloaded installer changed before installation.");
            InstallerSignature.Verify(file);

            using var parent = Process.GetCurrentProcess();
            var ticks = parent.StartTime.ToUniversalTime().Ticks;
            using var pipe = new NamedPipeServerStream($"Syphon.Update.{parent.Id}.{ticks}", PipeDirection.InOut, 1,
                PipeTransmissionMode.Byte, PipeOptions.Asynchronous | PipeOptions.CurrentUserOnly);
            var launch = new ProcessStartInfo(file) { UseShellExecute = true, Verb = "runas", WorkingDirectory = Path.GetDirectoryName(file)! };
            foreach (var argument in new[] { "--update", root, "--parent-process", parent.Id.ToString(), "--parent-start",
                ticks.ToString(), "--restart", "--qt-launcher", launcherId.ToString(), "--qt-launcher-start", launcherStart.ToString() })
                launch.ArgumentList.Add(argument);
            using var installer = Process.Start(launch) ?? throw new IOException("Windows could not start the update installer.");
            using var deadline = CancellationTokenSource.CreateLinkedTokenSource(token);
            deadline.CancelAfter(TimeSpan.FromSeconds(30));
            do
            {
                await pipe.WaitForConnectionAsync(deadline.Token);
                if (GetNamedPipeClientProcessId(pipe.SafePipeHandle, out var clientId) && clientId == installer.Id)
                    break;
                pipe.Disconnect();
            } while (true);
            using var reader = new StreamReader(pipe, Encoding.UTF8, false, 128, leaveOpen: true);
            if (await reader.ReadLineAsync(deadline.Token) != "READY")
                throw new IOException("Setup could not prepare the update.");
            if (!queueIdle())
                throw new IOException("A transfer started while Setup was preparing. Wait for it to finish, then retry the update.");
            using var writer = new StreamWriter(pipe, new UTF8Encoding(false), leaveOpen: true) { AutoFlush = true };
            await writer.WriteAsync("COMMIT\n");
            committed = true;
        }
        catch (System.ComponentModel.Win32Exception error) when (error.NativeErrorCode == 1223)
        {
            throw new IOException("Windows update approval was declined. Syphon is still open.", error);
        }
        catch (OperationCanceledException) when (!token.IsCancellationRequested)
        {
            throw new IOException("Setup did not confirm the update in time. Syphon is still open.");
        }
        finally
        {
            lock (gate)
                if (!committed)
                    installing = false;
        }
    }

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetNamedPipeClientProcessId(SafePipeHandle pipe, out uint processId);

    private sealed class InlineProgress(Action<(long Received, long? Total)> report)
        : IProgress<(long Received, long? Total)>
    {
        public void Report((long Received, long? Total) value) => report(value);
    }

    internal sealed record Snapshot(string Stage, int Percent, string? Error = null);
}
