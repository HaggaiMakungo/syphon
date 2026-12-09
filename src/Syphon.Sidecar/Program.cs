using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using Syphon.Core;
using Syphon.Engine;

// Newline-delimited JSON bridge between a UI host (Tauri) and DownloadCoordinator.
//   in : {"id":1,"cmd":"add","url":"https://...","name":"optional.bin"}
//        cmds: list, add, pause, resume, remove, retry   (pause/resume/remove/retry take "task")
//   out: {"id":1,"ok":true,"result":...} | {"id":1,"ok":false,"error":"..."}
//        {"event":"tasks","tasks":[...]}   whenever the task list changes
var data = Environment.GetEnvironmentVariable("SYPHON_SPIKE_DATA")
    ?? Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "SyphonSpike");
var downloads = Environment.GetEnvironmentVariable("SYPHON_SPIKE_DOWNLOADS")
    ?? Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), "Downloads", "Syphon Spike");
Directory.CreateDirectory(data); Directory.CreateDirectory(downloads);

var json = new JsonSerializerOptions(JsonSerializerDefaults.Web);
var stdout = new StreamWriter(Console.OpenStandardOutput(), new UTF8Encoding(false)) { AutoFlush = true };
var writeLock = new object();
void Send(object message) { lock (writeLock) stdout.WriteLine(JsonSerializer.Serialize(message, json)); }

await using var engine = await DownloadCoordinator.OpenAsync(Path.Combine(data, "store"));
using var quit = new CancellationTokenSource();

object Row(StoredDownload t) => new
{
    id = t.Id, name = t.Filename, url = t.Url, state = t.State.ToString(), received = t.Received, total = t.Total ?? t.EstimatedTotal,
    bytesPerSecond = t.BytesPerSecond, message = t.Message, failure = t.FailureCode, destination = t.Destination
};

var pusher = Task.Run(async () =>
{
    string? last = null;
    while (!quit.IsCancellationRequested)
    {
        var rows = engine.GetTasks().Select(Row).ToArray();
        var text = JsonSerializer.Serialize(rows, json);
        if (text != last) { last = text; Send(new { @event = "tasks", tasks = rows }); }
        try { await Task.Delay(400, quit.Token); } catch (OperationCanceledException) { }
    }
});

static string NameFor(Uri url, string? given)
{
    if (!string.IsNullOrWhiteSpace(given)) return Path.GetFileName(given);
    var tail = Path.GetFileName(url.AbsolutePath.TrimEnd('/'));
    return string.IsNullOrWhiteSpace(tail) ? "download.bin" : Uri.UnescapeDataString(tail);
}

Guid TaskId(JsonNode m) => Guid.Parse(m["task"]!.GetValue<string>());

async Task<object?> Handle(JsonNode m)
{
    switch (m["cmd"]?.GetValue<string>())
    {
        case "list": return engine.GetTasks().Select(Row).ToArray();
        case "add":
            if (!Uri.TryCreate(m["url"]?.GetValue<string>(), UriKind.Absolute, out var url)) throw new ArgumentException("Paste a full link.");
            var name = NameFor(url, m["name"]?.GetValue<string>());
            var dest = Path.Combine(downloads, name);
            for (var n = 2; File.Exists(dest); n++) dest = Path.Combine(downloads, $"{Path.GetFileNameWithoutExtension(name)} ({n}){Path.GetExtension(name)}");
            var added = engine.Add(url, dest, resolveFilenameFromResponse: string.IsNullOrWhiteSpace(m["name"]?.GetValue<string>()));
            engine.Resume(added.Id);
            return Row(engine.Get(added.Id));
        case "pause": await engine.PauseAsync(TaskId(m)); return null;
        case "resume": engine.Resume(TaskId(m)); return null;
        case "retry": return engine.RetryFailed(TaskId(m));
        case "remove": await engine.RemoveAsync(TaskId(m)); return null;
        default: throw new ArgumentException("Unknown command.");
    }
}

Send(new { @event = "ready", downloads });
string? line;
while ((line = await Console.In.ReadLineAsync()) is not null)
{
    JsonNode? m = null;
    try
    {
        m = JsonNode.Parse(line);
        var result = await Handle(m!);
        Send(new { id = m!["id"]?.GetValue<int>(), ok = true, result });
    }
    catch (Exception ex)
    {
        Send(new { id = m?["id"]?.GetValue<int>(), ok = false, error = ex.Message });
    }
}
quit.Cancel(); await pusher;
