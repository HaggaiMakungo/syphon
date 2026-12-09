using System.Windows;
using System.Windows.Controls;
using System.Windows.Data;
namespace Syphon.Setup;

public partial class SetupWindow
{
    private FrameworkElement? originalSetup;
    private SetupLocation? locationShell;
    private SetupWelcome? welcomeShell;
    private SetupMaintenanceView? maintenanceShell;
    private SetupCleanupView? cleanupShell;
    private SetupUninstallView? uninstallShell;
    private bool cleanupReceipt;
    private bool installationCancelled;

    private void UpdateWelcomeShell()
    {
        bool showLocation = installationCancelled || (!uninstall && step is >= 1 and <= 4) || (uninstall && step == 2);
        bool showUninstall = uninstall && (step == 0 || step == 4);
        bool showCleanup = !uninstall && step == 0 && (cleanupReceipt || CleanupButton.Tag is int total && total > 0);
        bool showWelcome = !uninstall && step == 0 && InstallationList.Items.Count == 0
            && !showCleanup;
        bool showMaintenance = !uninstall && step == 0 && InstallationList.Items.Count > 0
            && !showCleanup;
        if (originalSetup is null && (showWelcome || showMaintenance || showCleanup || showUninstall || showLocation))
        {
            originalSetup = (FrameworkElement)Content;
            Content = null;
            var host = new Grid();
            host.Children.Add(originalSetup);
            Content = host;
        }
        if (welcomeShell is null && showWelcome)
        {
            var host = (Grid)Content;
            welcomeShell = new SetupWelcome();
            welcomeShell.ContinueAction.Click += (_, _) => Next.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            welcomeShell.CloseAction.Click += CancelClick;
            welcomeShell.CancelAction.Click += CancelClick;
            host.Children.Add(welcomeShell);
        }
        if (maintenanceShell is null && showMaintenance)
        {
            maintenanceShell = new SetupMaintenanceView();
            maintenanceShell.InstalledCopies.SetBinding(ItemsControl.ItemsSourceProperty, new Binding("ItemsSource") { Source = InstallationList });
            maintenanceShell.InstalledCopies.SetBinding(System.Windows.Controls.Primitives.Selector.SelectedItemProperty, new Binding("SelectedItem") { Source = InstallationList, Mode = BindingMode.TwoWay });
            maintenanceShell.RepairButton.SetBinding(IsEnabledProperty, new Binding("IsEnabled") { Source = RepairButton });
            maintenanceShell.Failure.SetBinding(TextBlock.TextProperty, new Binding("Text") { Source = Error });
            maintenanceShell.Failure.SetBinding(VisibilityProperty, new Binding("Visibility") { Source = Error });
            maintenanceShell.RepairButton.Click += RepairClick;
            maintenanceShell.UninstallButton.Click += MaintenanceUninstallClick;
            maintenanceShell.ContinueAction.Click += (_, _) => Next.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            maintenanceShell.CloseAction.Click += CancelClick;
            maintenanceShell.CancelAction.Click += CancelClick;
            ((Grid)Content).Children.Add(maintenanceShell);
        }
        if (cleanupShell is null && showCleanup)
        {
            cleanupShell = new SetupCleanupView();
            cleanupShell.ShowEntries(maintenance.FindCleanup());
            cleanupShell.CleanupButton.Click += CleanupClick;
            cleanupShell.CloseAction.Click += CancelClick;
            cleanupShell.CancelAction.Click += CancelClick;
            void ContinueSetup(object? _, RoutedEventArgs __) {
                cleanupReceipt = false;
                CleanupButton.Tag = 0;
                ShowStep(0);
            }
            cleanupShell.ContinueAction.Click += ContinueSetup;
            cleanupShell.SkipButton.Click += ContinueSetup;
            ((Grid)Content).Children.Add(cleanupShell);
        }
        if (uninstallShell is null && showUninstall)
        {
            uninstallShell = new SetupUninstallView();
            uninstallShell.RemoveAction.Click += (_, _) => Next.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            uninstallShell.RemoveAction.SetBinding(IsEnabledProperty, new Binding("IsEnabled") { Source = Next });
            uninstallShell.Failure.SetBinding(TextBlock.TextProperty, new Binding("Text") { Source = Error });
            uninstallShell.Failure.SetBinding(VisibilityProperty, new Binding("Visibility") { Source = Error });
            uninstallShell.CancelAction.Click += CancelUninstallConfirmation;
            uninstallShell.CloseButton.Click += CancelClick;
            uninstallShell.CloseRunningApp.Click += (_, _) => CloseRunningSyphon(helperRemovalRoot ?? removalRoot ?? AppContext.BaseDirectory);
            uninstallShell.FinishAction.Click += CancelClick;
            ((Grid)Content).Children.Add(uninstallShell);
        }
        if (uninstallShell is not null)
        {
            uninstallShell.Visibility = showUninstall ? Visibility.Visible : Visibility.Collapsed;
            uninstallShell.Confirmation.Visibility = step == 4 ? Visibility.Collapsed : Visibility.Visible;
            uninstallShell.Result.Visibility = step == 4 ? Visibility.Visible : Visibility.Collapsed;
            if (showUninstall && step == 0)
            {
                var target = helperRemovalRoot ?? removalRoot ?? AppContext.BaseDirectory;
                var receipt = removalRoot is null ? null : InstallationList.SelectedItem as InstallReceipt;
                if (receipt is null && System.IO.File.Exists(System.IO.Path.Combine(target, InstallEngine.Marker)))
                {
                    try { receipt = InstallEngine.ReadReceipt(target); }
                    catch (Exception error) when (error is System.IO.IOException or UnauthorizedAccessException or System.Text.Json.JsonException)
                    {
                        // The removal handler validates the receipt again before changing files.
                    }
                }
                var version = receipt is null ? "Version unavailable" : $"Syphon {receipt.Version}";
                uninstallShell.RemovalTarget.Text = $"{version}\n{target}";
            }
        }
        if (locationShell is null && showLocation)
        {
            locationShell = new SetupLocation();
            locationShell.CloseRunningApp.Click += (_, _) => CloseRunningSyphon(Location.Text.Trim());
            locationShell.Folder.SetBinding(TextBox.TextProperty, new Binding("Text")
                { Source = Location, Mode = BindingMode.TwoWay, UpdateSourceTrigger = UpdateSourceTrigger.PropertyChanged });
            locationShell.Folder.SetBinding(TextBox.IsReadOnlyProperty, new Binding("IsReadOnly") { Source = Location });
            locationShell.ShortcutOption.SetBinding(CheckBox.IsCheckedProperty, new Binding("IsChecked")
                { Source = DesktopOption, Mode = BindingMode.TwoWay });
            locationShell.ShortcutOption.SetBinding(IsEnabledProperty, new Binding("IsEnabled") { Source = DesktopOption });
            locationShell.BrowseAction.SetBinding(IsEnabledProperty, new Binding("IsEnabled") { Source = BrowseLocation });
            locationShell.SpaceNote.SetBinding(TextBlock.TextProperty, new Binding("Text") { Source = SizeNote });
            locationShell.Failure.SetBinding(TextBlock.TextProperty, new Binding("Text") { Source = Error });
            locationShell.Failure.SetBinding(VisibilityProperty, new Binding("Visibility") { Source = Error });
            locationShell.InstallAction.SetBinding(ContentControl.ContentProperty, new Binding("Content") { Source = Next });
            locationShell.InstallAction.SetBinding(IsEnabledProperty, new Binding("IsEnabled") { Source = Next });
            locationShell.BrowseAction.Click += BrowseClick;
            locationShell.BackAction.Click += BackClick;
            locationShell.CancelAction.Click += CancelClick;
            locationShell.CloseAction.Click += CancelClick;
            locationShell.CloseResult.Click += CancelClick;
            locationShell.InstallAction.Click += (_, _) => Next.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            locationShell.ConnectAction.Click += (_, _) => { if (SkipBrowser.IsChecked != true) ReadyBrowser.IsChecked = true; Next.RaiseEvent(new RoutedEventArgs(Button.ClickEvent)); };
            locationShell.FinishClose.Click += (_, _) => Next.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            locationShell.ProgressValue.SetBinding(ProgressBar.ValueProperty, new Binding("Value") { Source = Progress });
            locationShell.ProgressStatus.SetBinding(TextBlock.TextProperty, new Binding("Text") { Source = Status });
            locationShell.ProgressPercent.SetBinding(TextBlock.TextProperty, new Binding("Text") { Source = Percent });
            locationShell.InstalledPath.SetBinding(TextBlock.TextProperty, new Binding("Text") { Source = FinishPath });
            locationShell.CancelAction.SetBinding(IsEnabledProperty, new Binding("IsEnabled") { Source = Cancel });
            locationShell.BrowserReady.SetBinding(RadioButton.IsCheckedProperty, new Binding("IsChecked") { Source = ReadyBrowser, Mode = BindingMode.TwoWay });
            locationShell.BrowserSkip.SetBinding(RadioButton.IsCheckedProperty, new Binding("IsChecked") { Source = SkipBrowser, Mode = BindingMode.TwoWay });
            locationShell.BrowserGuide.Click += ExtensionClick;
            locationShell.SkipAction.Click += (_, _) => { SkipBrowser.IsChecked = true; Next.RaiseEvent(new RoutedEventArgs(Button.ClickEvent)); };
            locationShell.ReviewBrowser.Click += ExtensionClick;
            locationShell.OpenApp.Click += OpenSyphonClick;
            locationShell.OpenApp.SetBinding(IsEnabledProperty, new Binding("IsEnabled") { Source = OpenSyphon });
            ((Grid)Content).Children.Add(locationShell);
        }
        if (locationShell is not null)
        {
            locationShell.CloseRunningApp.Visibility = !uninstall && step == 1 ? Visibility.Visible : Visibility.Collapsed;
            locationShell.Visibility = showLocation ? Visibility.Visible : Visibility.Collapsed;
            if (showLocation)
            {
                locationShell.ShowStage(step, uninstall, installationCancelled, maintenanceReceipt is not null || automaticUpdate, Heading.Text, FinishNote.Text);
                locationShell.MaintenanceVersions.Text = maintenanceReceipt is { } receipt
                    ? $"Installed version: {receipt.Version}\nPackage version: {PackageVersion}" : "";
                locationShell.MaintenanceVersions.Visibility = step == 1 && maintenanceReceipt is not null ? Visibility.Visible : Visibility.Collapsed;
                locationShell.CancellationSummary.Text = hadPreviousInstallation
                    ? "Your previous installation was preserved." : "Setup stopped before completing.";
            }
        }
        if (originalSetup is null) return;
        originalSetup!.Visibility = (showWelcome || showMaintenance || showCleanup || showUninstall || showLocation) ? Visibility.Collapsed : Visibility.Visible;
        if (welcomeShell is not null) welcomeShell.Visibility = showWelcome ? Visibility.Visible : Visibility.Collapsed;
        if (maintenanceShell is not null) maintenanceShell.Visibility = showMaintenance ? Visibility.Visible : Visibility.Collapsed;
        if (cleanupShell is not null) cleanupShell.Visibility = showCleanup ? Visibility.Visible : Visibility.Collapsed;
        MinWidth = showWelcome || showMaintenance || showCleanup || showUninstall || showLocation ? 360 : 590;
        Width = System.Math.Min(showWelcome || showMaintenance || showCleanup || showLocation || showUninstall ? 520 : 650, SystemParameters.WorkArea.Width - 32);
        SizeToContent = showWelcome ? SizeToContent.Manual : SizeToContent.Height;
        if (showWelcome) Height = 440;
    }

    private void CancelUninstallConfirmation(object sender, RoutedEventArgs e)
    {
        if (removalRoot is null)
        {
            CancelClick(sender, e);
            return;
        }

        uninstall = false;
        removalRoot = null;
        Title = WindowCaption.Text = "Syphon Setup";
        for (int i = 0; i < Steps.Children.Count; i++)
        {
            var border = (Border)Steps.Children[i];
            ((TextBlock)border.Child).Text = new[] { "1  Welcome", "2  Location", "3  Install", "4  Browser", "5  Finish" }[i];
            border.Visibility = Visibility.Visible;
        }
        InstallationChanged(InstallationList, new SelectionChangedEventArgs(
            System.Windows.Controls.Primitives.Selector.SelectionChangedEvent, new object[0], new object[0]));
        ShowStep(0);
        maintenanceShell?.UninstallButton.Focus();
    }
}
