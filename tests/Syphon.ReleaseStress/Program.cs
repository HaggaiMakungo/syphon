using System.Diagnostics;
using System.Security.Cryptography;
using System.Text.Json;
using Syphon.Core;
using Syphon.Engine;
using Syphon.TestServer;

if (args.Length != 2) throw new ArgumentException("Pass a fresh output folder and duration in hours.");
var root = Path.GetFullPath(args[0]);
if (Directory.Exists(root)) throw new IOException("Stress output must be a new folder.");
Directory.CreateDirectory(root);
var hours = double.Parse(args[1], System.Globalization.CultureInfo.InvariantCulture);
if (hours is <= 0 or > 24) throw new ArgumentOutOfRangeException(nameof(hours));
var duration = TimeSpan.FromHours(hours);
var clock = Stopwatch.StartNew();
await using var server = await FixtureServer.StartAsync();
await using var owner = await DownloadCoordinator.OpenAsync(Path.Combine(root, "store"));
using var metrics = new StreamWriter(Path.Combine(root, "metrics.jsonl")) { AutoFlush = true };
var completed = 0;
var round = 0;
try
{
    do
    {
        if (new DriveInfo(Path.GetPathRoot(root)!).AvailableFreeSpace < 10L*1024*1024*1024)
            throw new IOException("Less than 10 GiB of free disk space.");
        round++;
        var count = round == 1 ? 500 : 25;
        var items = Enumerable.Range(0, count).Select(i => owner.Add(
            new Uri(server.BaseAddress, "file?size=65536"), Path.Combine(root, $"{round}-{i}.bin"))).ToArray();
        // Reuse this coordinator for the entire run to expose retained state and resource growth.
        foreach (var item in items) owner.Resume(item.Id);
        await Task.WhenAll(items.Select(t => owner.WaitForIdleAsync(t.Id))).WaitAsync(TimeSpan.FromMinutes(5));
        foreach (var item in items)
        {
            var result = owner.Get(item.Id);
            if (result.State != DownloadState.Completed) throw new InvalidOperationException($"{result.Id}: {result.State}: {result.Message}");
            await using (var stream = File.OpenRead(result.Destination))
                if (stream.Length != 65536 || Convert.ToHexStringLower(await SHA256.HashDataAsync(stream)) != Payload.ExpectedHash(65536))
                    throw new InvalidDataException("Saved fixture bytes differ.");
            await owner.RemoveAsync(item.Id);
            File.Delete(result.Destination);
            completed++;
        }
        if (owner.GetTasks().Length != 0) throw new InvalidOperationException("Removed jobs remain in queue.");
        using var process = Process.GetCurrentProcess();
        var record = new { utc=DateTimeOffset.UtcNow, round, completed, elapsedSeconds=clock.Elapsed.TotalSeconds,
            privateBytes=process.PrivateMemorySize64, workingSet=process.WorkingSet64, handles=process.HandleCount,
            managedBytes=GC.GetTotalMemory(false), cpuSeconds=process.TotalProcessorTime.TotalSeconds,
            storeBytes=Directory.EnumerateFiles(Path.Combine(root,"store"), "*", SearchOption.AllDirectories).Sum(p=>new FileInfo(p).Length) };
        await metrics.WriteLineAsync(JsonSerializer.Serialize(record));
        Console.WriteLine($"PASS round {round}: {completed} transfers verified and removed; {clock.Elapsed}");
        if (clock.Elapsed < duration) await Task.Delay(TimeSpan.FromSeconds(Math.Min(30,(duration-clock.Elapsed).TotalSeconds)));
    } while (clock.Elapsed < duration);
    await File.WriteAllTextAsync(Path.Combine(root,"result.json"), JsonSerializer.Serialize(new {passed=true,round,completed,seconds=clock.Elapsed.TotalSeconds}));
    return 0;
}
catch (Exception error)
{
    await File.WriteAllTextAsync(Path.Combine(root,"result.json"), JsonSerializer.Serialize(new {passed=false,round,completed,error=error.ToString()}));
    Console.Error.WriteLine(error);
    return 1;
}
