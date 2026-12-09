using System.ComponentModel;
using Avalonia.Media;

namespace Syphon.App.Floating;

/// <summary>One list row, updated in place so hover and keyboard focus survive each refresh.</summary>
public sealed class FloatingRowModel(TransferRow row) : INotifyPropertyChanged
{
    public event PropertyChangedEventHandler? PropertyChanged;

    public TransferRow Row { get; private set; } = row;
    public Guid Id => Row.Id;
    public string Name => Row.Name;
    public string State => Row.State;
    public double Fraction => Row.Fraction;
    public string Tip => Row.Problem is null ? Row.Name : $"{Row.Name} · {Row.Problem.Title}";

    public bool IsQueued => Row.Kind == TransferKind.Queued;
    public bool IsPaused => Row.Kind == TransferKind.Paused;
    public bool IsFailed => Row.Problem is not null;
    public bool IsDone => Row.Kind == TransferKind.Done;
    public bool JustDone => Row.JustDone;
    public bool Leaving => Row.Leaving;

    public bool HasPrimary => Row.Problem is null || Row.Problem.Action != ProblemAction.None;
    public Geometry PrimaryIcon => Row.Kind switch
    {
        TransferKind.Done => FloatingIcons.Open,
        TransferKind.Retrying or TransferKind.Failed => FloatingIcons.Retry,
        TransferKind.Queued or TransferKind.Paused => FloatingIcons.Play,
        _ => FloatingIcons.Pause
    };
    public string PrimaryLabel => Row.Kind switch
    {
        TransferKind.Done => "Open file",
        TransferKind.Retrying => "Retry now",
        TransferKind.Failed => Row.Problem!.Action switch
        {
            ProblemAction.RetryNow => "Retry now",
            ProblemAction.Restart => "Restart",
            _ => "Retry"
        },
        TransferKind.Queued => "Start next",
        TransferKind.Paused => Row.RestartRequired ? "Restart from the beginning" : "Resume",
        _ => "Pause"
    };

    public bool HasFolder => Row.Kind != TransferKind.Queued;
    public Geometry RemoveIcon => IsDone ? FloatingIcons.Clear : FloatingIcons.Remove;
    public string RemoveLabel => IsDone ? "Clear from list" : "Remove";
    public bool IsDestructive => !IsDone;

    public void Update(TransferRow next)
    {
        Row = next;
        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(string.Empty));
    }
}

/// <summary>Lucide-style outlines on a 24-unit grid.</summary>
public static class FloatingIcons
{
    public static Geometry Pause { get; } = Geometry.Parse("M7,4 H9 A1,1 0 0 1 10,5 V19 A1,1 0 0 1 9,20 H7 A1,1 0 0 1 6,19 V5 A1,1 0 0 1 7,4 Z M15,4 H17 A1,1 0 0 1 18,5 V19 A1,1 0 0 1 17,20 H15 A1,1 0 0 1 14,19 V5 A1,1 0 0 1 15,4 Z");
    public static Geometry Play { get; } = Geometry.Parse("M6,4.5 A1,1 0 0 1 7.5,3.6 L19.5,11.1 A1,1 0 0 1 19.5,12.9 L7.5,20.4 A1,1 0 0 1 6,19.5 Z");
    public static Geometry Folder { get; } = Geometry.Parse("M6,14 L7.5,11.1 A2,2 0 0 1 9.2,10 H20 A2,2 0 0 1 21.9,12.6 L19.9,18.6 A2,2 0 0 1 18,20 H4 A2,2 0 0 1 2,18 V6 A2,2 0 0 1 4,4 H8 L10,6 H18 A2,2 0 0 1 20,8 V10");
    public static Geometry Remove { get; } = Geometry.Parse("M3,6 H21 M19,6 V20 A2,2 0 0 1 17,22 H7 A2,2 0 0 1 5,20 V6 M8,6 V4 A2,2 0 0 1 10,2 H14 A2,2 0 0 1 16,4 V6 M10,11 V17 M14,11 V17");
    public static Geometry Clear { get; } = Geometry.Parse("M18,6 L6,18 M6,6 L18,18");
    public static Geometry Open { get; } = Geometry.Parse("M21,13 V19 A2,2 0 0 1 19,21 H5 A2,2 0 0 1 3,19 V5 A2,2 0 0 1 5,3 H11 M15,3 H21 V9 M10,14 L21,3");
    public static Geometry Check { get; } = Geometry.Parse("M20,6 L9,17 L4,12");
    public static Geometry Retry { get; } = Geometry.Parse("M3,12 A9,9 0 1 0 6,5.3 L3,8 M3,3 V8 H8");
    public static Geometry Alert { get; } = Geometry.Parse("M10.3,3.9 L1.8,18 A2,2 0 0 0 3.5,21 H20.5 A2,2 0 0 0 22.2,18 L13.7,3.9 A2,2 0 0 0 10.3,3.9 Z M12,9 V13 M12,17 H12.01");
    public static Geometry Network { get; } = Geometry.Parse("M12,20 H12.01 M8.5,16.4 A5,5 0 0 1 15.5,16.4 M2,8.8 A15,15 0 0 1 6.2,6.2 M10.7,5 A15,15 0 0 1 22,8.8 M16.9,11.3 A10,10 0 0 1 19.1,12.9 M5,13 A10,10 0 0 1 10.2,10.2 M2,2 L22,22");
    public static Geometry Link { get; } = Geometry.Parse("M18.8,12.3 L20.5,10.5 A5,5 0 0 0 13.5,3.5 L11.7,5.2 M5.2,11.8 L3.5,13.5 A5,5 0 0 0 10.5,20.5 L12.2,18.8 M8,2 V5 M2,8 H5 M16,22 V19 M22,16 H19");
    public static Geometry Disk { get; } = Geometry.Parse("M22,12 H2 M5.5,5.1 L2,12 V18 A2,2 0 0 0 4,20 H20 A2,2 0 0 0 22,18 V12 L18.5,5.1 A2,2 0 0 0 16.8,4 H7.2 A2,2 0 0 0 5.5,5.1 Z M6,16 H6.01 M10,16 H10.01");
    public static Geometry ChevronUp { get; } = Geometry.Parse("M18,15 L12,9 L6,15");
    public static Geometry ChevronDown { get; } = Geometry.Parse("M6,9 L12,15 L18,9");
    public static Geometry Pin { get; } = Geometry.Parse("M12,17 V22 M5,17 H19 V15 L16,12 V5 L18,3 H6 L8,5 V12 L5,15 Z");
}
