using System.ComponentModel;
using System.Runtime.CompilerServices;
using Avalonia.Media;
using Syphon.Core;
using Syphon.Engine;

namespace Syphon.App.ViewModels;

public sealed class DownloadItemViewModel : INotifyPropertyChanged
{
    private static readonly IBrush LavenderAccent = SolidColorBrush.Parse("#8f85f0");
    private static readonly IBrush PausedAccent = SolidColorBrush.Parse("#6b6778");
    private static readonly IBrush CompletedAccent = SolidColorBrush.Parse("#6ee7b7");
    private static readonly IBrush FailedAccent = SolidColorBrush.Parse("#ffb8c2");
    private static readonly IBrush MutedText = SolidColorBrush.Parse("#b6afbf");

    private static readonly IBrush ActiveWash = new LinearGradientBrush
    {
        StartPoint = new Avalonia.RelativePoint(0, 0, Avalonia.RelativeUnit.Relative),
        EndPoint = new Avalonia.RelativePoint(1, 0, Avalonia.RelativeUnit.Relative),
        GradientStops =
        {
            new GradientStop(Color.Parse("#298f85f0"), 0),
            new GradientStop(Color.Parse("#0f8f85f0"), 1)
        }
    };

    private static readonly IBrush PausedWash = SolidColorBrush.Parse("#09ffffff");

    private StoredDownload task;
    private Guid[] memberIds = [];
    private string? collectionFolder;
    private DownloadState? collectionState;
    private double collectionBytesPerSecond;
    private string filename = "";
    private string subtitle = "";
    private string primaryActionText = "Resume";
    private double fraction;
    private bool showWash;
    private IBrush accentBrush = LavenderAccent;
    private IBrush washBrush = ActiveWash;
    private IBrush subtitleBrush = MutedText;
    private bool canPause;
    private bool canResume;
    private bool canRestart;
    private bool canOpen;
    private bool canOpenFolder;
    private int needsReviewCount;
    private bool canReviewSpotify;

    public event PropertyChangedEventHandler? PropertyChanged;

    public Guid Id { get; }

    private readonly List<double> history = [];
    private string tone = "active";
    private string sizeLine = "";
    private int segmentsTotal;
    private int segmentsDone;

    /// <summary>Recent speed samples, oldest first, for the hero graph.</summary>
    public IReadOnlyList<double> History => history;

    /// <summary>"active", "paused", "failed" or "done": picks the progress bar's colouring.</summary>
    public string Tone
    {
        get => tone;
        private set => SetField(ref tone, value);
    }

    /// <summary>"3.76 GB of 6.81 GB" for a file, the collection summary for a playlist.</summary>
    public string SizeLine
    {
        get => sizeLine;
        private set => SetField(ref sizeLine, value);
    }

    public int SegmentsTotal
    {
        get => segmentsTotal;
        private set => SetField(ref segmentsTotal, value);
    }

    public int SegmentsDone
    {
        get => segmentsDone;
        private set => SetField(ref segmentsDone, value);
    }

    public bool IsSegmented => segmentsTotal > 1;
    public bool IsSingle => !IsCollection;
    public bool IsUnfinished => State is not (DownloadState.Completed or DownloadState.Failed or DownloadState.Cancelled);
    public bool IsRunning => State is DownloadState.Starting or DownloadState.Downloading;
    public bool IsDone => State == DownloadState.Completed;
    public bool IsFailed => State == DownloadState.Failed;

    /// <summary>True while the right-hand label is a live percentage rather than a state word.</summary>
    public bool IsPercent => State is not (DownloadState.Completed or DownloadState.Failed or DownloadState.Cancelled or DownloadState.Queued);

    public string RightLabel => State switch
    {
        DownloadState.Completed => "Done",
        DownloadState.Failed => "Failed",
        DownloadState.Cancelled => "Cancelled",
        DownloadState.Queued => "Queued",
        _ => PercentText
    };

    private bool isExpanded;
    private IReadOnlyList<ChildRow> children = [];
    public bool IsExpanded
    {
        get => isExpanded;
        set { if (SetField(ref isExpanded, value)) PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(ShowChildren))); }
    }
    public IReadOnlyList<ChildRow> Children
    {
        get => children;
        private set { children = value; PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(Children))); PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(ShowChildren))); }
    }
    public bool ShowChildren => isExpanded && (children.Count > 0 || canReviewSpotify);
    public string ReviewRowText => needsReviewCount == 1 ? "1 track needs review" : $"{needsReviewCount} tracks need review";

    public sealed record ChildRow(string Name, string Right, bool IsDone);

    public string PercentText => $"{(int)Math.Floor(Fraction * 100)}%";

    public string SpeedNumber => SplitSpeed().number;
    public string SpeedUnit => SplitSpeed().unit;

    private (string number, string unit) SplitSpeed()
    {
        var text = FormatBytes(BytesPerSecond);
        var cut = text.IndexOf(' ');
        return cut < 0 ? (text, "") : (text[..cut], text[(cut + 1)..] + "/s");
    }

    public void AddSpeedSample()
    {
        if (history.Count == 0 && !(IsRunning && BytesPerSecond > 0))
            return;
        history.Add(IsRunning ? BytesPerSecond : 0);
        if (history.Count > 60)
            history.RemoveAt(0);
    }

    private void RaiseDerived()
    {
        foreach (var name in new[] { nameof(IsDone), nameof(IsFailed), nameof(IsPercent), nameof(RightLabel), nameof(IsSegmented), nameof(IsSingle), nameof(IsUnfinished), nameof(IsRunning), nameof(PercentText), nameof(SpeedNumber), nameof(SpeedUnit) })
            PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(name));
    }
    public StoredDownload Task => task;
    public bool IsCollection => memberIds.Length > 0;
    public IReadOnlyList<Guid> MemberIds => memberIds;
    public string Destination => collectionFolder ?? task.Destination;
    public DownloadState State => collectionState ?? task.State;
    public double BytesPerSecond => IsCollection ? collectionBytesPerSecond : task.BytesPerSecond;
    public bool NeedsRestart { get; private set; }
    public bool CanShowDetails => CanOpen && !IsCollection;
    public Guid? SpotifyCollectionId { get; private set; }
    public bool IsSpotifyCollection => SpotifyCollectionId is not null;

    public int NeedsReviewCount
    {
        get => needsReviewCount;
        private set { if (SetField(ref needsReviewCount, value)) PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(ReviewRowText))); }
    }

    public bool CanReviewSpotify
    {
        get => canReviewSpotify;
        private set { if (SetField(ref canReviewSpotify, value)) PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(ShowChildren))); }
    }

    public string Filename
    {
        get => filename;
        private set => SetField(ref filename, value);
    }

    public string Subtitle
    {
        get => subtitle;
        private set => SetField(ref subtitle, value);
    }

    public string PrimaryActionText
    {
        get => primaryActionText;
        private set => SetField(ref primaryActionText, value);
    }

    public double Fraction
    {
        get => fraction;
        private set => SetField(ref fraction, value);
    }

    public bool ShowWash
    {
        get => showWash;
        private set => SetField(ref showWash, value);
    }

    public IBrush AccentBrush
    {
        get => accentBrush;
        private set => SetField(ref accentBrush, value);
    }

    public IBrush WashBrush
    {
        get => washBrush;
        private set => SetField(ref washBrush, value);
    }

    public IBrush SubtitleBrush
    {
        get => subtitleBrush;
        private set => SetField(ref subtitleBrush, value);
    }

    public bool CanPause
    {
        get => canPause;
        private set => SetField(ref canPause, value);
    }

    public bool CanResume
    {
        get => canResume;
        private set => SetField(ref canResume, value);
    }

    public bool CanRestart
    {
        get => canRestart;
        private set => SetField(ref canRestart, value);
    }

    public bool CanOpen
    {
        get => canOpen;
        private set
        {
            if (SetField(ref canOpen, value))
                PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(CanShowDetails)));
        }
    }

    public bool CanOpenFolder
    {
        get => canOpenFolder;
        private set => SetField(ref canOpenFolder, value);
    }

    public DownloadItemViewModel(StoredDownload initial)
    {
        Id = initial.Id;
        task = initial;
        Apply(initial);
    }

    public DownloadItemViewModel(
        Guid groupId,
        string title,
        string folder,
        StoredDownload[] members,
        int expectedCount,
        string itemNoun,
        SpotifyCollection? spotifyCollection = null)
    {
        Id = groupId;
        task = members[0];
        UpdateFromCollection(title, folder, members, expectedCount, itemNoun, spotifyCollection);
    }

    public void UpdateFrom(StoredDownload updated)
    {
        memberIds = [];
        collectionFolder = null;
        collectionState = null;
        collectionBytesPerSecond = 0;
        SpotifyCollectionId = null;
        NeedsReviewCount = 0;
        CanReviewSpotify = false;
        task = updated;
        Children = [];
        Apply(updated);
    }

    public void UpdateFromCollection(
        string title,
        string folder,
        StoredDownload[] members,
        int expectedCount,
        string itemNoun,
        SpotifyCollection? spotifyCollection = null)
    {
        task = members[0];
        memberIds = members.Select(m => m.Id).ToArray();
        collectionFolder = folder;
        SpotifyCollectionId = spotifyCollection?.Id;

        var completed = members.Count(m => m.State == DownloadState.Completed);
        var failed = members.Count(m => m.State == DownloadState.Failed);
        var cancelled = members.Count(m => m.State == DownloadState.Cancelled);
        var unmatchedCount = spotifyCollection?.Unmatched.Length ?? 0;
        var totalExpected = Math.Max(expectedCount, members.Length);
        var allSaved = completed == totalExpected && totalExpected > 0 && unmatchedCount == 0;

        var pausable = members.Any(m => m.State is DownloadState.Queued or DownloadState.Starting
            or DownloadState.Downloading or DownloadState.RetryWaiting or DownloadState.Assembling);
        var active = members.Any(m => m.State is DownloadState.Starting or DownloadState.Downloading
            or DownloadState.Assembling or DownloadState.Publishing or DownloadState.Pausing);

        var reviewCount = spotifyCollection is not null ? failed + cancelled + unmatchedCount : 0;
        NeedsReviewCount = reviewCount;
        CanReviewSpotify = spotifyCollection is not null && reviewCount > 0;

        var state = members.Any(m => m.State == DownloadState.Publishing) ? DownloadState.Publishing :
            pausable ? DownloadState.Downloading :
            allSaved ? DownloadState.Completed :
            cancelled > 0 && completed + cancelled == members.Length && unmatchedCount == 0 ? DownloadState.Cancelled :
            failed > 0 || (spotifyCollection is not null && unmatchedCount > 0 && completed == members.Length) ? DownloadState.Failed :
            DownloadState.Paused;

        collectionState = state;
        var speed = members.Sum(m => m.BytesPerSecond);
        collectionBytesPerSecond = speed;

        Filename = title;
        var nextFraction = totalExpected > 0 ? Math.Clamp((double)completed / totalExpected, 0, 1) : 0;
        Fraction = nextFraction;
        ShowWash = (active || state == DownloadState.Paused) && nextFraction > 0;
        WashBrush = state == DownloadState.Paused ? PausedWash : ActiveWash;

        AccentBrush = state switch
        {
            DownloadState.Completed => CompletedAccent,
            DownloadState.Failed => FailedAccent,
            DownloadState.Paused or DownloadState.Cancelled => PausedAccent,
            _ => LavenderAccent
        };

        SubtitleBrush = state == DownloadState.Failed ? FailedAccent : MutedText;

        CanPause = pausable;
        CanResume = !pausable && members.Any(m => m.State is DownloadState.Paused or DownloadState.Failed or DownloadState.Cancelled && !m.RestartRequired);
        CanRestart = !pausable && members.Any(m => m.State is DownloadState.Paused or DownloadState.Failed or DownloadState.Cancelled);
        NeedsRestart = members.Any(m => m.RestartRequired);
        CanOpen = state == DownloadState.Completed;
        CanOpenFolder = !string.IsNullOrWhiteSpace(folder);
        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(CanShowDetails)));

        PrimaryActionText = state switch
        {
            _ when pausable => "Pause",
            DownloadState.Completed => "Open folder",
            _ when CanReviewSpotify => $"Review ({reviewCount})",
            DownloadState.Failed when members.Any(m => m.RestartRequired) => "Restart",
            _ => "Resume"
        };

        var parts = new List<string> { $"{completed} of {totalExpected} {itemNoun} saved" };
        if (speed > 0)
            parts.Add($"{FormatBytes(speed)}/s");
        if (spotifyCollection is not null)
        {
            if (reviewCount > 0)
                parts.Add($"{reviewCount} need review");
        }
        else
        {
            if (failed > 0)
                parts.Add($"{failed} failed");
            if (cancelled > 0)
                parts.Add($"{cancelled} cancelled");
        }
        Subtitle = string.Join(" · ", parts);

        Tone = state switch
        {
            DownloadState.Completed => "done",
            DownloadState.Failed => "failed",
            DownloadState.Paused or DownloadState.Cancelled => "paused",
            _ => "active"
        };
        SizeLine = Subtitle;
        SegmentsTotal = totalExpected;
        SegmentsDone = completed;
        Children = members.Select(m =>
        {
            var den = m.Total ?? m.EstimatedTotal ?? 0;
            var right = m.State switch
            {
                DownloadState.Completed => "Done",
                DownloadState.Failed => "Failed",
                DownloadState.Cancelled => "Cancelled",
                DownloadState.Queued => "Queued",
                _ => den > 0 ? $"{(int)Math.Floor(Math.Clamp((double)m.Received / den, 0, 1) * 100)}%" : m.State.ToString()
            };
            return new ChildRow(m.Filename, right, m.State == DownloadState.Completed);
        }).ToArray();
        RaiseDerived();
    }

    private void Apply(StoredDownload t)
    {
        Filename = t.Filename;

        var denominator = t.Total ?? t.EstimatedTotal ?? 0;
        var nextFraction = denominator > 0 ? Math.Clamp((double)t.Received / denominator, 0, 1) : 0;
        var active = t.State is DownloadState.Starting or DownloadState.Downloading or DownloadState.Assembling or DownloadState.Publishing or DownloadState.Pausing;
        var pausable = t.State is DownloadState.Queued or DownloadState.Starting or DownloadState.Downloading or DownloadState.RetryWaiting or DownloadState.Assembling;

        Fraction = nextFraction;
        ShowWash = (active || t.State == DownloadState.Paused) && nextFraction > 0;
        WashBrush = t.State == DownloadState.Paused ? PausedWash : ActiveWash;

        AccentBrush = t.State switch
        {
            DownloadState.Completed => CompletedAccent,
            DownloadState.Failed => FailedAccent,
            DownloadState.Paused or DownloadState.Cancelled => PausedAccent,
            _ => LavenderAccent
        };

        SubtitleBrush = t.State == DownloadState.Failed ? FailedAccent : MutedText;

        CanPause = pausable;
        CanResume = t.State is DownloadState.Paused or DownloadState.Failed or DownloadState.Cancelled && !t.RestartRequired;
        CanRestart = t.State is DownloadState.Paused or DownloadState.Failed or DownloadState.Cancelled;
        NeedsRestart = t.RestartRequired;
        CanOpen = t.State == DownloadState.Completed;
        CanOpenFolder = !string.IsNullOrWhiteSpace(t.Destination);

        PrimaryActionText = t.State switch
        {
            _ when pausable => "Pause",
            DownloadState.Completed => "Open",
            DownloadState.Failed => t.RestartRequired ? "Restart" : "Retry",
            _ => "Resume"
        };

        var stateLabel = t.State switch
        {
            DownloadState.RetryWaiting => "Retry waiting",
            _ => t.State.ToString()
        };

        var detail = BuildDetail(t, denominator, nextFraction);
        Subtitle = string.IsNullOrEmpty(detail) ? stateLabel : $"{stateLabel} · {detail}";

        Tone = t.State switch
        {
            DownloadState.Completed => "done",
            DownloadState.Failed => "failed",
            DownloadState.Paused or DownloadState.Cancelled or DownloadState.Queued => "paused",
            _ => "active"
        };
        SizeLine = denominator > 0 ? $"{FormatBytes(t.Received)} of {(t.Total is null ? "~" : "")}{FormatBytes(denominator)}" : (t.Received > 0 ? FormatBytes(t.Received) : stateLabel);
        SegmentsTotal = 0;
        SegmentsDone = 0;
        RaiseDerived();
    }

    private static string BuildDetail(StoredDownload t, long denominator, double frac)
    {
        if (t.State == DownloadState.Downloading)
        {
            var parts = new List<string>();
            if (t.Connections > 1)
                parts.Add($"{t.Connections} connections");
            if (denominator > 0)
            {
                var prefix = t.Total is null ? "~" : "";
                parts.Add($"{FormatBytes(t.Received)} / {prefix}{FormatBytes(denominator)}");
            }
            else if (t.Received > 0)
            {
                parts.Add(FormatBytes(t.Received));
            }
            if (t.BytesPerSecond > 0)
                parts.Add($"{FormatBytes(t.BytesPerSecond)}/s");
            if (denominator > 0)
                parts.Add($"{(int)Math.Floor(frac * 100)}%");
            return parts.Count > 0 ? string.Join(" · ", parts) : t.Message;
        }

        if (t.State == DownloadState.Paused)
        {
            var parts = new List<string>();
            if (denominator > 0 && t.Received > 0)
                parts.Add($"{FormatBytes(t.Received)} / {FormatBytes(denominator)} · {(int)Math.Floor(frac * 100)}%");
            if (!string.IsNullOrWhiteSpace(t.Message))
                parts.Add(t.Message);
            return string.Join(" · ", parts);
        }

        if (t.State == DownloadState.Completed)
        {
            var sizeText = FormatBytes(t.Total ?? t.Received);
            return t.Sha256 is not null ? $"{sizeText} · SHA-256 verified" : sizeText;
        }

        return t.Message;
    }

    public static string FormatBytes(double bytes)
    {
        if (bytes < 1024)
            return $"{bytes:0} B";
        if (bytes < 1024 * 1024)
            return $"{bytes / 1024d:0.#} KB";
        if (bytes < 1024L * 1024 * 1024)
            return $"{bytes / (1024d * 1024d):0.##} MB";
        return $"{bytes / (1024d * 1024d * 1024d):0.##} GB";
    }

    private bool SetField<T>(ref T field, T value, [CallerMemberName] string? propertyName = null)
    {
        if (EqualityComparer<T>.Default.Equals(field, value))
            return false;
        field = value;
        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(propertyName));
        return true;
    }
}
