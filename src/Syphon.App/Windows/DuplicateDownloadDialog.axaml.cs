using Avalonia.Interactivity;
using Syphon.App.Services;
using Syphon.App.ViewModels;
using Syphon.Core;

namespace Syphon.App.Windows;

public enum DuplicateResolution
{
    Cancel = 0,
    UseExisting = 1,
    SaveNumbered = 2,
    ReplaceExisting = 3
}

public partial class DuplicateDownloadDialog : DialogWindow
{
    public DuplicateResolution Resolution { get; private set; } = DuplicateResolution.Cancel;
    public bool RememberChoice => RememberCheckBox.IsChecked == true;

    // Required for XAML runtime loader (AVLN3001); runtime callers use DuplicateDownloadDialog(DuplicateMatch, string).
    public DuplicateDownloadDialog() : this(new DuplicateMatch("download.bin", null, true, true), "download (2).bin") { }

    public DuplicateDownloadDialog(DuplicateMatch match, string numberedPreviewName)
    {
        InitializeComponent();

        var existing = match.ExistingTask;
        var name = existing?.Filename ?? Path.GetFileName(match.Destination);
        var folder = Path.GetDirectoryName(match.Destination) ?? "";

        HeadlineText.Text = existing is not null
            ? "Already in your downloads"
            : "This file already exists on disk";

        FilenameText.Text = name;
        NewNameText.Text = name;
        FolderText.Text = folder;

        if (existing is not null)
        {
            var sizePart = existing.Total is long total && total > 0
                ? $" · {DownloadItemViewModel.FormatBytes(total)}"
                : existing.Received > 0
                    ? $" · {DownloadItemViewModel.FormatBytes(existing.Received)} saved"
                    : "";
            DetailText.Text = $"{FormatState(existing.State)}{sizePart}";
            var denominator = existing.Total ?? existing.EstimatedTotal ?? 0;
            if (denominator > 0 && existing.State != DownloadState.Completed)
            {
                ExistingMeter.Fraction = Math.Clamp((double)existing.Received / denominator, 0, 1);
                ExistingMeter.IsVisible = true;
            }
        }
        else if (match.FileExistsOnDisk)
        {
            var length = SafeFileLength(match.Destination);
            DetailText.Text = length is long len
                ? $"Existing file on disk · {DownloadItemViewModel.FormatBytes(len)}"
                : "Existing file on disk";
        }
        else
        {
            DetailText.Text = "A matching download already exists.";
        }

        UseExistingButton.IsVisible = existing is not null || match.FileExistsOnDisk;
        UseExistingButton.Content = existing is { State: DownloadState.Paused or DownloadState.Failed }
            ? "Resume existing download"
            : existing is not null
                ? "Use existing download"
                : "Keep existing file";

        SaveNumberedButton.Content = $"Save as \"{numberedPreviewName}\"";
        ReplaceButton.IsEnabled = match.CanReplace;
        if (!match.CanReplace)
            ReplaceButton.Content = "Replace existing file (finish or remove active download first)";
    }

    private static string FormatState(DownloadState state) => state switch
    {
        DownloadState.Downloading => "Downloading",
        DownloadState.Paused => "Paused",
        DownloadState.Completed => "Completed",
        DownloadState.Failed => "Failed",
        DownloadState.Queued => "Queued",
        DownloadState.RetryWaiting => "Retrying",
        DownloadState.Assembling => "Assembling",
        DownloadState.Publishing => "Finalizing",
        _ => state.ToString()
    };

    private static long? SafeFileLength(string path)
    {
        try
        {
            var info = new FileInfo(path);
            return info.Exists ? info.Length : null;
        }
        catch
        {
            return null;
        }
    }

    private void SelectAndClose(DuplicateResolution choice)
    {
        Resolution = choice;
        Close(choice);
    }

    private void OnUseExistingClicked(object? sender, RoutedEventArgs e) => SelectAndClose(DuplicateResolution.UseExisting);

    private void OnSaveNumberedClicked(object? sender, RoutedEventArgs e) => SelectAndClose(DuplicateResolution.SaveNumbered);

    private void OnReplaceClicked(object? sender, RoutedEventArgs e) => SelectAndClose(DuplicateResolution.ReplaceExisting);

    private void OnCancelClicked(object? sender, RoutedEventArgs e) => SelectAndClose(DuplicateResolution.Cancel);
}
