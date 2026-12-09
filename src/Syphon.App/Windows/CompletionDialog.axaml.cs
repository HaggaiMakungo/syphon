using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Threading;
using Syphon.App.Services;
using Syphon.App.ViewModels;
using Syphon.Engine;

namespace Syphon.App.Windows;

public partial class CompletionDialog : DialogWindow
{
    private readonly EngineHost engine;
    private readonly StoredDownload task;
    private Point? dragOrigin;
    private bool dragging;
    private int copyGeneration;

    // Required for XAML runtime loader (AVLN3001); runtime callers use CompletionDialog(EngineHost, StoredDownload).
    public CompletionDialog() : this(new EngineHost(), CreatePlaceholderTask()) { }

    public CompletionDialog(EngineHost engine, StoredDownload task)
    {
        this.engine = engine;
        this.task = task;
        InitializeComponent();

        FilenameText.Text = task.Filename;
        var sizeText = DownloadItemViewModel.FormatBytes(task.Total ?? task.Received);
        SubtitleText.Text = task.Sha256 is not null
            ? $"{sizeText} · SHA-256 verified · Download complete"
            : $"{sizeText} · Download complete";

        PathText.Text = task.Destination;
        ToolTip.SetTip(PathText, task.Destination);
        OpenWithButton.IsVisible = OperatingSystem.IsWindows();
    }

    private static StoredDownload CreatePlaceholderTask() => new()
    {
        Url = "https://example.invalid/file.bin",
        Destination = "file.bin",
        PartPath = "file.bin.part"
    };

    private void OnOpenClicked(object? sender, RoutedEventArgs e)
    {
        ClearError();
        try { engine.OpenFile(task.Destination); }
        catch (Exception ex) { ShowError(ex.Message); }
    }

    private void OnOpenFolderClicked(object? sender, RoutedEventArgs e)
    {
        ClearError();
        try { engine.RevealInFolder(task.Destination); }
        catch (Exception ex) { ShowError(ex.Message); }
    }

    private void OnOpenWithClicked(object? sender, RoutedEventArgs e)
    {
        ClearError();
        try { engine.OpenWith(task.Destination); }
        catch (Exception ex) { ShowError(ex.Message); }
    }

    private async void OnCopyPathClicked(object? sender, RoutedEventArgs e)
    {
        ClearError();
        try
        {
            if (Clipboard is null)
                return;
            var gen = ++copyGeneration;
            await Clipboard.SetTextAsync(task.Destination);
            CopyPathButton.Content = "Copied";
            await Task.Delay(1500);
            if (gen == copyGeneration && IsVisible)
                Dispatcher.UIThread.Post(() =>
                {
                    if (gen == copyGeneration && IsVisible)
                        CopyPathButton.Content = "Copy file path";
                });
        }
        catch (Exception ex)
        {
            ShowError(ex.Message);
        }
    }

    private void OnCloseFooterClicked(object? sender, RoutedEventArgs e) => Close();

    private void OnDragPointerPressed(object? sender, PointerPressedEventArgs e)
    {
        if (e.GetCurrentPoint(DragFileHandle).Properties.IsLeftButtonPressed)
            dragOrigin = e.GetPosition(DragFileHandle);
    }

    private void OnDragPointerReleased(object? sender, PointerReleasedEventArgs e) => dragOrigin = null;

    private async void OnDragPointerMoved(object? sender, PointerEventArgs e)
    {
        if (dragging || dragOrigin is not { } origin)
            return;

        if (!e.GetCurrentPoint(DragFileHandle).Properties.IsLeftButtonPressed)
        {
            dragOrigin = null;
            return;
        }

        var current = e.GetPosition(DragFileHandle);
        if (Math.Abs(current.X - origin.X) < 4 && Math.Abs(current.Y - origin.Y) < 4)
            return;

        dragging = true;
        dragOrigin = null;
        ClearError();
        try
        {
            if (!File.Exists(task.Destination))
            {
                ShowError("The completed file no longer exists on disk.");
                return;
            }

            var storageFile = await StorageProvider.TryGetFileFromPathAsync(new Uri(Path.GetFullPath(task.Destination)));
            if (storageFile is null)
            {
                ShowError("Could not prepare the file for drag and drop.");
                return;
            }

            var data = new DataObject();
            data.Set(DataFormats.Files, new[] { storageFile });
            await DragDrop.DoDragDrop(e, data, DragDropEffects.Move | DragDropEffects.Copy);
        }
        catch (Exception ex)
        {
            ShowError(ex.Message);
        }
        finally
        {
            dragging = false;
        }
    }

    private void ClearError()
    {
        ErrorText.IsVisible = false;
        ErrorText.Text = "";
    }

    private void ShowError(string message)
    {
        ErrorText.Text = message;
        ErrorText.IsVisible = true;
    }
}
