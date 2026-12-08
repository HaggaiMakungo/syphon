using System.Text.Json;

namespace Syphon.App.Services;

public sealed record AppPreferences
{
    private static readonly JsonSerializerOptions JsonOptions = new() { WriteIndented = true };

    public string? SaveFolder { get; init; }
    public bool ShowCompletionDialogs { get; init; } = true;
    public bool MinimizeToTray { get; init; }
    public bool PreferSingleConnection { get; init; }
    public int MaximumConnectionsPerFile { get; init; } = 4;
    public int MaximumConcurrentDownloads { get; init; } = 2;
    public long GlobalSpeedLimitKiB { get; init; }
    public string DuplicateAction { get; init; } = "";

    public static AppPreferences Load(string path)
    {
        try
        {
            if (!File.Exists(path))
                return new AppPreferences();

            var loaded = JsonSerializer.Deserialize<AppPreferences>(File.ReadAllText(path), JsonOptions);
            return loaded is null ? new AppPreferences() : loaded.Sanitized();
        }
        catch
        {
            return new AppPreferences();
        }
    }

    public void Save(string path)
    {
        var directory = Path.GetDirectoryName(path);
        if (!string.IsNullOrWhiteSpace(directory))
            Directory.CreateDirectory(directory);

        File.WriteAllText(path, JsonSerializer.Serialize(Sanitized(), JsonOptions));
    }

    public AppPreferences Sanitized() => this with
    {
        SaveFolder = string.IsNullOrWhiteSpace(SaveFolder) ? null : SaveFolder.Trim(),
        MaximumConnectionsPerFile = Math.Clamp(MaximumConnectionsPerFile, 1, 16),
        MaximumConcurrentDownloads = Math.Clamp(MaximumConcurrentDownloads, 1, 8),
        GlobalSpeedLimitKiB = Math.Max(0, GlobalSpeedLimitKiB),
        DuplicateAction = DuplicateAction is "existing" or "numbered" or "replace" ? DuplicateAction : ""
    };
}
