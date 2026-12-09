using System.Collections.ObjectModel;
using System.ComponentModel;
using System.Runtime.CompilerServices;
using Avalonia.Threading;
using Syphon.App.Services;
using Syphon.Core;
using Syphon.Engine;

namespace Syphon.App.ViewModels;

public sealed class DownloadsViewModel : INotifyPropertyChanged
{
    public static readonly IReadOnlyList<string> FilterOptions =
    [
        "All downloads",
        "Active",
        "Paused",
        "Completed",
        "Failed",
        "Cancelled"
    ];

    private readonly EngineHost engine;
    private readonly Dictionary<Guid, DownloadItemViewModel> itemsById = [];
    private readonly Dictionary<Guid, DownloadState> lastStates = [];
    private readonly HashSet<Guid> finalizingReplacements = [];
    private readonly HashSet<Guid> failedReplacements = [];
    private bool hasInitialSnapshot;
    private string searchQuery = "";
    private string selectedFilter = "All downloads";
    private string errorMessage = "";
    private string statusCountText = "0 downloads";
    private string activeSpeedText = "";
    private bool hasActiveSpeed;
    private bool isEmpty = true;
    private bool hasAnyTasks;
    private bool isFiltered;
    private string emptyHeadline = "No downloads yet";
    private string emptyBody = "Drop in a direct file URL, video page, or Spotify link. Syphon handles segmentation, resume, and verification automatically.";

    public event PropertyChangedEventHandler? PropertyChanged;
    public event Action<StoredDownload>? DownloadCompleted;

    public ObservableCollection<DownloadItemViewModel> FilteredItems { get; } = [];

    /// <summary>What the "Everything else" stack shows: the matches minus the one in the spotlight.</summary>
    public ObservableCollection<DownloadItemViewModel> Tiles { get; } = [];

    public ObservableCollection<FilterChip> FilterChips { get; } =
    [
        new("All downloads", "All"),
        new("Active", "Active"),
        new("Paused", "Paused"),
        new("Completed", "Completed"),
        new("Failed", "Failed")
    ];

    private DownloadItemViewModel? hero;
    private Guid? pinnedId;
    private string matchCountText = "";

    /// <summary>The download in the spotlight, or null when nothing is running or a filter is on.</summary>
    public DownloadItemViewModel? Hero
    {
        get => hero;
        private set
        {
            if (SetField(ref hero, value))
            {
                OnPropertyChanged(nameof(HasHero));
                OnPropertyChanged(nameof(TilesLabel));
            }
        }
    }

    public bool HasHero => hero is not null;
    public string TilesLabel => hero is not null ? "Everything else" : "";
    public string MatchCountText { get => matchCountText; private set => SetField(ref matchCountText, value); }

    /// <summary>Puts a running single download in the spotlight.</summary>
    public void Pin(DownloadItemViewModel item)
    {
        if (!item.IsSingle || !item.IsUnfinished)
            return;
        pinnedId = item.Id;
        Refresh();
    }

    public sealed class FilterChip(string filter, string label) : INotifyPropertyChanged
    {
        private int count;
        private bool isSelected;
        public event PropertyChangedEventHandler? PropertyChanged;
        public string Filter { get; } = filter;
        public string Label { get; } = label;
        public int Count { get => count; set { if (count != value) { count = value; PropertyChanged?.Invoke(this, new(nameof(Count))); } } }
        public bool IsSelected { get => isSelected; set { if (isSelected != value) { isSelected = value; PropertyChanged?.Invoke(this, new(nameof(IsSelected))); } } }
    }

    public DownloadsViewModel(EngineHost engine)
    {
        this.engine = engine;
    }

    public string SearchQuery
    {
        get => searchQuery;
        set
        {
            if (SetField(ref searchQuery, value ?? ""))
            {
                OnPropertyChanged(nameof(HasSearchQuery));
                Refresh();
            }
        }
    }

    public bool HasSearchQuery => !string.IsNullOrEmpty(searchQuery);

    public string SelectedFilter
    {
        get => selectedFilter;
        set
        {
            if (SetField(ref selectedFilter, string.IsNullOrWhiteSpace(value) ? "All downloads" : value))
                Refresh();
        }
    }

    public string ErrorMessage
    {
        get => errorMessage;
        set
        {
            if (SetField(ref errorMessage, value ?? ""))
                OnPropertyChanged(nameof(HasError));
        }
    }

    public bool HasError => !string.IsNullOrEmpty(errorMessage);

    public string StatusCountText
    {
        get => statusCountText;
        private set => SetField(ref statusCountText, value);
    }

    public string ActiveSpeedText
    {
        get => activeSpeedText;
        private set => SetField(ref activeSpeedText, value);
    }

    public bool HasActiveSpeed
    {
        get => hasActiveSpeed;
        private set => SetField(ref hasActiveSpeed, value);
    }

    public bool IsEmpty
    {
        get => isEmpty;
        private set => SetField(ref isEmpty, value);
    }

    public bool HasAnyTasks
    {
        get => hasAnyTasks;
        private set => SetField(ref hasAnyTasks, value);
    }

    public bool IsFiltered
    {
        get => isFiltered;
        private set => SetField(ref isFiltered, value);
    }

    public string EmptyHeadline
    {
        get => emptyHeadline;
        private set => SetField(ref emptyHeadline, value);
    }

    public string EmptyBody
    {
        get => emptyBody;
        private set => SetField(ref emptyBody, value);
    }

    public void Refresh()
    {
        if (engine.Coordinator is null)
        {
            if (engine.IsInitializing)
            {
                IsEmpty = false;
                StatusCountText = "Loading…";
                return;
            }
            if (!string.IsNullOrEmpty(engine.StartupError))
                ErrorMessage = engine.StartupError;
            UpdateEmptyState(0, 0);
            return;
        }

        var tasks = engine.Coordinator.GetTasks();
        var seen = new HashSet<Guid>(tasks.Length);
        var matching = new List<DownloadItemViewModel>(tasks.Length);
        var query = searchQuery.Trim();

        var activeCount = 0;
        double activeSpeed = 0;
        var newlyCompleted = new List<StoredDownload>();

        foreach (var task in tasks)
        {
            var hadPrior = lastStates.TryGetValue(task.Id, out var priorState);
            if (task.State == DownloadState.Completed && task.ReplacementTarget is not null)
            {
                if (!failedReplacements.Contains(task.Id) && finalizingReplacements.Add(task.Id))
                    _ = FinalizeReplacementAsync(task.Id);
            }
            else if (hasInitialSnapshot &&
                     task.YoutubePlaylist is null &&
                     task.SpotifyCollection is null &&
                     task.State == DownloadState.Completed &&
                     (!hadPrior || priorState != DownloadState.Completed))
            {
                newlyCompleted.Add(task);
            }
            lastStates[task.Id] = task.State;

            if (task.State == DownloadState.Downloading && task.BytesPerSecond > 0)
            {
                activeCount++;
                activeSpeed += task.BytesPerSecond;
            }

            if (task.YoutubePlaylist is null && task.SpotifyCollection is null)
            {
                seen.Add(task.Id);
                if (!itemsById.TryGetValue(task.Id, out var vm))
                {
                    vm = new DownloadItemViewModel(task);
                    itemsById[task.Id] = vm;
                }
                else
                {
                    vm.UpdateFrom(task);
                }

                if (MatchesFilter(vm, query, selectedFilter))
                    matching.Add(vm);
            }
        }

        foreach (var group in tasks.Where(t => t.YoutubePlaylist is not null).GroupBy(t => t.YoutubePlaylist!.Id))
        {
            var members = group.ToArray();
            var info = members[0].YoutubePlaylist!;
            var folder = Path.GetDirectoryName(members[0].Destination) ?? engine.EffectiveDownloadFolder;
            seen.Add(info.Id);

            if (!itemsById.TryGetValue(info.Id, out var vm))
            {
                vm = new DownloadItemViewModel(info.Id, info.Title, folder, members, info.VideoCount, "videos");
                itemsById[info.Id] = vm;
            }
            else
            {
                vm.UpdateFromCollection(info.Title, folder, members, info.VideoCount, "videos");
            }

            if (MatchesFilter(vm, query, selectedFilter))
                matching.Add(vm);
        }

        foreach (var group in tasks.Where(t => t.SpotifyCollection is not null).GroupBy(t => t.SpotifyCollection!.Id))
        {
            var members = group.ToArray();
            var info = members[0].SpotifyCollection!;
            var folder = Path.GetDirectoryName(members[0].Destination) ?? engine.EffectiveDownloadFolder;
            seen.Add(info.Id);

            if (!itemsById.TryGetValue(info.Id, out var vm))
            {
                vm = new DownloadItemViewModel(info.Id, info.Name, folder, members, info.TrackCount, "tracks", info);
                itemsById[info.Id] = vm;
            }
            else
            {
                vm.UpdateFromCollection(info.Name, folder, members, info.TrackCount, "tracks", info);
            }

            if (MatchesFilter(vm, query, selectedFilter))
                matching.Add(vm);
        }

        hasInitialSnapshot = true;

        foreach (var staleId in itemsById.Keys.Where(id => !seen.Contains(id)).ToArray())
        {
            itemsById.Remove(staleId);
            lastStates.Remove(staleId);
            finalizingReplacements.Remove(staleId);
            failedReplacements.Remove(staleId);
        }

        SyncFilteredItems(matching);
        foreach (var item in itemsById.Values.Where(v => seen.Contains(v.Id)))
            item.AddSpeedSample();
        UpdateSpotlight(matching, seen);

        var totalCount = seen.Count;
        var visibleCount = matching.Count;
        var filtered = !string.IsNullOrEmpty(query) || selectedFilter != "All downloads";

        StatusCountText = totalCount == 1
            ? (visibleCount == 1 ? "1 download" : "0 of 1 download")
            : (visibleCount == totalCount
                ? $"{visibleCount} downloads"
                : $"{visibleCount} of {totalCount} downloads");

        HasActiveSpeed = activeCount > 0;
        ActiveSpeedText = activeCount > 0
            ? $"· {activeCount} active · {DownloadItemViewModel.FormatBytes(activeSpeed)}/s"
            : "";

        HasAnyTasks = totalCount > 0;
        IsFiltered = filtered;
        UpdateEmptyState(totalCount, visibleCount);

        if (engine.Preferences.ShowCompletionDialogs)
        {
            foreach (var completed in newlyCompleted)
                DownloadCompleted?.Invoke(completed);
        }
    }

    private async Task FinalizeReplacementAsync(Guid taskId)
    {
        try
        {
            var coordinator = engine.Coordinator;
            if (coordinator is null)
                return;

            var finalized = await Task.Run(() => coordinator.FinalizeDuplicateReplacement(taskId));
            Dispatcher.UIThread.Post(() =>
            {
                finalizingReplacements.Remove(taskId);
                Refresh();
                if (finalized.ReplacementTarget is null && engine.Preferences.ShowCompletionDialogs)
                    DownloadCompleted?.Invoke(finalized);
            });
        }
        catch (Exception ex)
        {
            Dispatcher.UIThread.Post(() =>
            {
                failedReplacements.Add(taskId);
                finalizingReplacements.Remove(taskId);
                ErrorMessage = ex.Message;
                Refresh();
            });
        }
    }

    private void UpdateSpotlight(List<DownloadItemViewModel> matching, HashSet<Guid> seen)
    {
        var all = itemsById.Values.Where(v => seen.Contains(v.Id)).ToList();
        foreach (var chip in FilterChips)
        {
            chip.Count = all.Count(v => MatchesFilter(v, "", chip.Filter));
            chip.IsSelected = chip.Filter == selectedFilter;
        }

        var plain = string.IsNullOrWhiteSpace(searchQuery) && selectedFilter == "All downloads";
        DownloadItemViewModel? spotlight = null;
        if (plain)
        {
            spotlight = all.FirstOrDefault(v => v.Id == pinnedId && v.IsSingle && v.IsUnfinished)
                ?? all.Where(v => v.IsSingle && v.IsRunning).OrderByDescending(v => v.BytesPerSecond).FirstOrDefault();
            if (spotlight is null)
                pinnedId = null;
        }

        Hero = spotlight;
        SyncList(Tiles, matching.Where(v => v != spotlight).ToList());
        MatchCountText = plain ? "" : $"{matching.Count} of {all.Count}";
    }

    private void UpdateEmptyState(int totalCount, int visibleCount)
    {
        IsEmpty = visibleCount == 0;
        if (totalCount == 0)
        {
            EmptyHeadline = "No downloads yet";
            EmptyBody = "Drop in a direct file URL, video page, or Spotify link. Syphon handles segmentation, resume, and verification automatically.";
        }
        else if (visibleCount == 0)
        {
            EmptyHeadline = "No matching downloads";
            EmptyBody = "Try a different filename or clear your search and status filter.";
        }
    }

    private static bool MatchesFilter(DownloadItemViewModel vm, string query, string filter)
    {
        if (!string.IsNullOrEmpty(query) &&
            !vm.Filename.Contains(query, StringComparison.OrdinalIgnoreCase))
            return false;

        return filter switch
        {
            "All downloads" => true,
            "Active" => vm.State is DownloadState.Queued or DownloadState.Starting or DownloadState.Downloading or DownloadState.Pausing or DownloadState.RetryWaiting or DownloadState.Assembling or DownloadState.Publishing,
            "Paused" => vm.State == DownloadState.Paused,
            "Completed" => vm.State == DownloadState.Completed,
            "Failed" => vm.State == DownloadState.Failed,
            "Cancelled" => vm.State == DownloadState.Cancelled,
            _ => true
        };
    }

    private void SyncFilteredItems(List<DownloadItemViewModel> desired) => SyncList(FilteredItems, desired);

    private static void SyncList(ObservableCollection<DownloadItemViewModel> FilteredItems, List<DownloadItemViewModel> desired)
    {
        var desiredSet = desired.Select(x => x.Id).ToHashSet();
        for (var i = FilteredItems.Count - 1; i >= 0; i--)
        {
            if (!desiredSet.Contains(FilteredItems[i].Id))
                FilteredItems.RemoveAt(i);
        }

        for (var i = 0; i < desired.Count; i++)
        {
            var item = desired[i];
            if (i < FilteredItems.Count && FilteredItems[i].Id == item.Id)
                continue;

            var existingIndex = -1;
            for (var j = i + 1; j < FilteredItems.Count; j++)
            {
                if (FilteredItems[j].Id == item.Id)
                {
                    existingIndex = j;
                    break;
                }
            }

            if (existingIndex >= 0)
                FilteredItems.Move(existingIndex, i);
            else
                FilteredItems.Insert(i, item);
        }
    }

    public void ClearFilters()
    {
        SearchQuery = "";
        SelectedFilter = "All downloads";
    }

    public async Task RunPrimaryActionAsync(DownloadItemViewModel item)
    {
        ErrorMessage = "";
        try
        {
            if (item.CanPause)
            {
                await PauseAsync(item);
                return;
            }
            if (item.State == DownloadState.Completed)
            {
                OpenFile(item);
                return;
            }
            if (item.State == DownloadState.Failed && item.NeedsRestart)
            {
                Restart(item);
                return;
            }
            Resume(item);
        }
        catch (Exception ex)
        {
            ErrorMessage = ex.Message;
        }
    }

    public async Task PauseAsync(DownloadItemViewModel item)
    {
        if (engine.Coordinator is null)
            return;
        ErrorMessage = "";
        try
        {
            if (item.IsCollection)
            {
                foreach (var id in item.MemberIds)
                    await engine.Coordinator.PauseAsync(id);
            }
            else
            {
                await engine.Coordinator.PauseAsync(item.Id);
            }
            Refresh();
        }
        catch (Exception ex)
        {
            ErrorMessage = ex.Message;
        }
    }

    public void Resume(DownloadItemViewModel item)
    {
        if (engine.Coordinator is null)
            return;
        ErrorMessage = "";
        try
        {
            if (item.IsCollection)
            {
                foreach (var id in item.MemberIds)
                {
                    var member = engine.Coordinator.Get(id);
                    if (member.State is DownloadState.Paused or DownloadState.Failed or DownloadState.Cancelled &&
                        !member.RestartRequired)
                        engine.Coordinator.Resume(id);
                }
            }
            else
            {
                engine.Coordinator.Resume(item.Id);
            }
            Refresh();
        }
        catch (Exception ex)
        {
            ErrorMessage = ex.Message;
        }
    }

    public void Restart(DownloadItemViewModel item)
    {
        if (engine.Coordinator is null)
            return;
        ErrorMessage = "";
        try
        {
            if (item.IsCollection)
            {
                foreach (var id in item.MemberIds)
                {
                    if (engine.Coordinator.Get(id).State != DownloadState.Completed)
                        engine.Coordinator.Restart(id);
                }
            }
            else
            {
                engine.Coordinator.Restart(item.Id);
            }
            Refresh();
        }
        catch (Exception ex)
        {
            ErrorMessage = ex.Message;
        }
    }

    public async Task RemoveAsync(DownloadItemViewModel item, bool deletePartial)
    {
        if (engine.Coordinator is null)
            return;
        ErrorMessage = "";
        try
        {
            if (item.IsCollection)
            {
                foreach (var id in item.MemberIds)
                    await engine.Coordinator.RemoveAsync(id, deletePartial);
            }
            else
            {
                await engine.Coordinator.RemoveAsync(item.Id, deletePartial);
            }
            Refresh();
        }
        catch (Exception ex)
        {
            ErrorMessage = ex.Message;
        }
    }

    public void OpenFile(DownloadItemViewModel item)
    {
        ErrorMessage = "";
        try
        {
            if (item.IsCollection)
                engine.RevealInFolder(item.Destination);
            else
                engine.OpenFile(item.Destination);
        }
        catch (Exception ex)
        {
            ErrorMessage = ex.Message;
        }
    }

    public void OpenFolder(DownloadItemViewModel item)
    {
        ErrorMessage = "";
        try
        {
            engine.RevealInFolder(item.Destination);
        }
        catch (Exception ex)
        {
            ErrorMessage = ex.Message;
        }
    }

    private bool SetField<T>(ref T field, T value, [CallerMemberName] string? propertyName = null)
    {
        if (EqualityComparer<T>.Default.Equals(field, value))
            return false;
        field = value;
        OnPropertyChanged(propertyName);
        return true;
    }

    private void OnPropertyChanged([CallerMemberName] string? propertyName = null) =>
        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(propertyName));
}
