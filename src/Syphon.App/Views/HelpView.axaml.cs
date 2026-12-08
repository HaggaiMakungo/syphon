using Avalonia.Controls;
using Avalonia.Interactivity;
using Syphon.App.Services;

namespace Syphon.App.Views;

public partial class HelpView : UserControl
{
    private EngineHost? engine;

    public HelpView()
    {
        InitializeComponent();
    }

    public void Attach(EngineHost host)
    {
        engine = host;
        DataDirectoryText.Text = host.DataDirectory;
        ToolTip.SetTip(DataDirectoryText, host.DataDirectory);
    }

    private void OnOpenDataFolderClicked(object? sender, RoutedEventArgs e)
    {
        ErrorText.IsVisible = false;
        if (engine is null)
            return;

        try
        {
            Directory.CreateDirectory(engine.DataDirectory);
            engine.RevealInFolder(engine.DataDirectory);
        }
        catch (Exception ex)
        {
            ErrorText.Text = ex.Message;
            ErrorText.IsVisible = true;
        }
    }
}
