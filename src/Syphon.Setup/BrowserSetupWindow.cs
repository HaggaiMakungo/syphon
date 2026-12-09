using System.IO;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Diagnostics;
using Microsoft.Win32;
namespace Syphon.Setup;
internal sealed class BrowserSetupWindow : Window
{
 internal BrowserSetupWindow(string root)
 {
  Title = "Browser setup";
  Width = Math.Min(520, SystemParameters.WorkArea.Width - 32);
  Height = Math.Min(440, SystemParameters.WorkArea.Height - 32);
  WindowStartupLocation = WindowStartupLocation.CenterOwner;
  ResizeMode = ResizeMode.NoResize;
  WindowStyle = WindowStyle.None;
  AllowsTransparency = true;
  Background = Brushes.Transparent;
  FontFamily = new FontFamily(new Uri("pack://application:,,,/"), "./Fonts/#Chivo");
  FontSize = 13;
  Foreground = Brush("#EEEAF2");

  var layout = new DockPanel();
  var surface = new Grid();
  var grain = new System.Windows.Media.Imaging.BitmapImage(new Uri("pack://application:,,,/Syphon.Setup;component/Brand/browser-setup-grain.png"));
  surface.Children.Add(new Border
  {
   CornerRadius = new CornerRadius(25), IsHitTestVisible = false,
   Background = new ImageBrush(grain)
   {
    Opacity = 0.07, TileMode = TileMode.Tile, ViewportUnits = BrushMappingMode.Absolute,
    Viewport = new Rect(0, 0, grain.PixelWidth, grain.PixelHeight)
   }
  });
  surface.Children.Add(layout);
  Content = new Border
  {
   CornerRadius = new CornerRadius(26), BorderThickness = new Thickness(1),
   BorderBrush = Brush("#14FFFFFF"), Background = Gradient("#2C2C30", "#222225"), Child = surface
  };
  var chrome = new DockPanel { Height = 36, Margin = new Thickness(16, 8, 8, 6) };
  var close = SetupHeader.CreateCloseButton("Close");
  close.Click += (_, _) => Close();
  DockPanel.SetDock(close, Dock.Right);
  chrome.Children.Add(close);

  var brand = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
  brand.Children.Add(SetupHeader.CreateLogo());
  var caption = Text("Browser setup", "#EEEAF2", 12.5);
  caption.FontWeight = FontWeights.Bold;
  caption.LineHeight = double.NaN;
  caption.VerticalAlignment = VerticalAlignment.Center;
  caption.FontFamily = new FontFamily(new Uri("pack://application:,,,/"), "./Fonts/#Chivo");
  caption.Margin = new Thickness(9, 0, 0, 0);
  brand.Children.Add(caption);
  chrome.Children.Add(brand);
  chrome.MouseLeftButtonDown += (_, e) => { if (e.LeftButton == System.Windows.Input.MouseButtonState.Pressed) DragMove(); };
  DockPanel.SetDock(chrome, Dock.Top);
  layout.Children.Add(chrome);

  var folder = Path.Combine(root, "extensions");
  var status = new TextBlock { Foreground = Brush("#B4AFB9"), FontSize = 11, TextWrapping = TextWrapping.Wrap, Margin = new Thickness(2, 2, 2, 0), Visibility = Visibility.Collapsed };
  System.Windows.Automation.AutomationProperties.SetLiveSetting(status, System.Windows.Automation.AutomationLiveSetting.Polite);
  void Report(string message) { status.Text = message; status.Visibility = Visibility.Visible; }
  void Copy(string value, string confirmation)
  {
   try { Clipboard.SetText(value); Report(confirmation); }
   catch (System.Runtime.InteropServices.ExternalException) { Report("The clipboard is busy. Try again."); }
  }

  // Dock: Back to Setup
  var dock = new Border { Height = 48, CornerRadius = new CornerRadius(24), Background = Brush("#0B0B0D"), Padding = new Thickness(6), Margin = new Thickness(8, 6, 8, 8) };
  var back = new Button { Style = (Style)Application.Current.FindResource("PillPrimary"), Content = "Back to Setup", Padding = new Thickness(22, 0, 22, 0), HorizontalAlignment = HorizontalAlignment.Right, IsCancel = true };
  back.Click += (_, _) => Close();
  dock.Child = back;
  DockPanel.SetDock(dock, Dock.Bottom);
  layout.Children.Add(dock);

  var panel = new StackPanel();
  var well = new SetupWovenWell { CornerRadius = new CornerRadius(18), Padding = new Thickness(16, 12, 8, 4), Margin = new Thickness(8, 0, 8, 0), Child = new ScrollViewer { Content = panel, VerticalScrollBarVisibility = ScrollBarVisibility.Auto, HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled } };
  layout.Children.Add(well);
  panel.Children.Add(new TextBlock { Style = (Style)Application.Current.FindResource("CrownHeading"), Text = "Connect your browser", Margin = new Thickness(0, 0, 8, 8) });

  // Chrome | Edge switch
  var switchGrid = new System.Windows.Controls.Primitives.UniformGrid { Columns = 2 };
  panel.Children.Add(new Border { CornerRadius = new CornerRadius(16), Background = Brush("#0B0B0D"), Padding = new Thickness(3), Margin = new Thickness(0, 0, 8, 8), Child = switchGrid });
  Button Segment(string label)
  {
   var segment = new Button { Style = (Style)Application.Current.FindResource("Pill"), Content = label, Height = 26, FontSize = 11.5 };
   switchGrid.Children.Add(segment);
   return segment;
  }
  var chromeButton = Segment("Chrome");
  var edgeButton = Segment("Edge");
  var address = new TextBlock { FontFamily = new FontFamily("Consolas"), FontSize = 11.5, Foreground = Brush("#C2BAFF"), VerticalAlignment = VerticalAlignment.Center };
  var selectedEdge = false;
  void SelectBrowser(bool edge)
  {
   selectedEdge = edge;
   address.Text = edge ? "edge://extensions" : "chrome://extensions";
   foreach (var (button, on) in new[] { (chromeButton, !edge), (edgeButton, edge) })
   {
    button.Background = on ? Brush("#338F85F0") : Brushes.Transparent;
    button.Foreground = on ? Brush("#E4DEFC") : Brush("#B4AFB9");
   }
  }
  SelectBrowser(false);
  chromeButton.Click += (_, _) => SelectBrowser(false);
  edgeButton.Click += (_, _) => SelectBrowser(true);

  // Step cards
  StackPanel Step(string number, string title, string? detail)
  {
   var card = new Border { CornerRadius = new CornerRadius(14), Background = (Brush)Application.Current.FindResource("CrownCard"), Padding = new Thickness(12, 10, 12, 10), Margin = new Thickness(0, 0, 8, 7) };
   var grid = new Grid();
   grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
   grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
   var badge = new Grid { Width = 22, Height = 22, VerticalAlignment = VerticalAlignment.Top, Margin = new Thickness(0, 0, 11, 0) };
   badge.Children.Add(new System.Windows.Shapes.Ellipse { Fill = Brush("#338F85F0") });
   badge.Children.Add(new TextBlock { Text = number, FontSize = 11, FontWeight = FontWeights.Bold, Foreground = Brush("#D9D3FF"), HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center });
   grid.Children.Add(badge);
   var content = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
   content.Children.Add(new TextBlock { Text = title, FontSize = 12, FontWeight = FontWeights.Bold, Foreground = Brush("#EEEAF2"), TextWrapping = TextWrapping.Wrap });
   if (detail is not null) content.Children.Add(new TextBlock { Text = detail, FontSize = 10.5, LineHeight = 15, Foreground = Brush("#B4AFB9"), TextWrapping = TextWrapping.Wrap, Margin = new Thickness(0, 1, 0, 0) });
   Grid.SetColumn(content, 1);
   grid.Children.Add(content);
   card.Child = grid;
   panel.Children.Add(card);
   return content;
  }
  Button Small(string label)
  {
   var button = new Button { Style = (Style)Application.Current.FindResource("PillSmall"), Content = label };
   return button;
  }

  var first = Step("1", "Open the extensions page", null);
  var addressRow = new Border { CornerRadius = new CornerRadius(10), Background = Brush("#0B0B0D"), Padding = new Thickness(10, 4, 4, 4), Margin = new Thickness(0, 7, 0, 0) };
  var addressGrid = new Grid();
  addressGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
  addressGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
  var copyAddress = Small("Copy address");
  copyAddress.Height = 24; copyAddress.FontSize = 10.5;
  copyAddress.Click += (_, _) => Copy(address.Text, "Address copied.");
  Grid.SetColumn(copyAddress, 1);
  addressGrid.Children.Add(address);
  addressGrid.Children.Add(copyAddress);
  addressRow.Child = addressGrid;
  first.Children.Add(addressRow);

  Step("2", "Turn on Developer mode", "Use the switch at the top right of the page.");
  var third = Step("3", "Choose Load unpacked", "Select the Syphon extension folder.");
  var actions = new WrapPanel { Margin = new Thickness(0, 8, 0, 0) };
  third.Children.Add(actions);
  var openFolder = Small("Open extension folder");
  openFolder.Margin = new Thickness(0, 0, 6, 0);
  openFolder.Click += (_, _) =>
  {
   try
   {
    if (!Directory.Exists(folder)) throw new IOException("The extension folder was not found. Run setup with browser integration enabled.");
    Process.Start(new ProcessStartInfo(folder) { UseShellExecute = true });
   }
   catch (Exception ex) { Report(ex.Message); }
  };
  var copyFolder = Small("Copy folder path");
  copyFolder.Click += (_, _) => Copy(folder, "Folder path copied.");
  actions.Children.Add(openFolder);
  actions.Children.Add(copyFolder);

  var distribution = BrowserDistribution.Load(root);
  if (distribution.ChromeExtensionId is not null || distribution.EdgeExtensionId is not null)
  {
   var store = Small("Open browser store listing");
   store.HorizontalAlignment = HorizontalAlignment.Left;
   store.Click += (_, _) =>
   {
    var url = distribution.StoreUrl(selectedEdge);
    if (url is null) { Report("The store listing for this browser is not available yet."); return; }
    try { OpenBrowser(selectedEdge, url); }
    catch (Exception ex) { Report(ex.Message); }
   };
   panel.Children.Add(store);
  }
  panel.Children.Add(status);
 }


 private static Button Action(string label, double width = double.NaN, double height = 34, int radius = 2, bool woven = false)
 {
  if (!woven)
  {
   return new Button
   {
    Style = (Style)Application.Current.FindResource("Pill"),
    Content = label, Width = width, Height = height, Padding = new Thickness(14, 0, 14, 0)
   };
  }
  var face = new FrameworkElementFactory(typeof(SetupWovenWell), "Face");
  face.SetValue(Border.CornerRadiusProperty, new CornerRadius(radius));
  face.SetValue(Border.BorderBrushProperty, new TemplateBindingExtension(Control.BorderBrushProperty));
  face.SetValue(Border.BorderThicknessProperty, new TemplateBindingExtension(Control.BorderThicknessProperty));
  face.SetValue(Border.BackgroundProperty, new TemplateBindingExtension(Control.BackgroundProperty));
  var content = new FrameworkElementFactory(typeof(ContentPresenter));
  content.SetValue(FrameworkElement.HorizontalAlignmentProperty, HorizontalAlignment.Center);
  content.SetValue(FrameworkElement.VerticalAlignmentProperty, VerticalAlignment.Center);
  content.SetValue(FrameworkElement.MarginProperty, new TemplateBindingExtension(Control.PaddingProperty));
  face.AppendChild(content);
  var template = new ControlTemplate(typeof(Button)) { VisualTree = face };
  var hover = new Trigger { Property = UIElement.IsMouseOverProperty, Value = true };
  hover.Setters.Add(new Setter(UIElement.OpacityProperty, 0.85, "Face"));
  template.Triggers.Add(hover);
  var focus = new Trigger { Property = UIElement.IsKeyboardFocusedProperty, Value = true };
  focus.Setters.Add(new Setter(Border.BorderBrushProperty, Brush("#9989EF"), "Face"));
  focus.Setters.Add(new Setter(Border.BorderThicknessProperty, new Thickness(2), "Face"));
  template.Triggers.Add(focus);
  return new Button
  {
   BorderBrush = Brush("#24FFFFFF"), BorderThickness = new Thickness(0, 1, 0, 0),
   Content = label, Width = width, Height = height, Padding = new Thickness(10, 0, 10, 0),
   Background = Gradient("#39363F", "#25232A"), Foreground = Brush("#EEEAF2"),
   Cursor = System.Windows.Input.Cursors.Hand, Template = template, FontSize = 13
  };
 }

 private static LinearGradientBrush Gradient(string top, string bottom) =>
  new(Brush(top).Color, Brush(bottom).Color, new Point(0, 0), new Point(0, 1));

 private static void OpenBrowser(bool edge,string url) {
  var name=edge?"msedge.exe":"chrome.exe";
  foreach(var hive in new[]{RegistryHive.CurrentUser,RegistryHive.LocalMachine}) {
   using var baseKey=RegistryKey.OpenBaseKey(hive,RegistryView.Registry64);
   using var key=baseKey.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\App Paths\"+name);
   if(key?.GetValue("") is string value) {
    var path=value.Trim('"');
    if(File.Exists(path)&&Path.GetFileName(path).Equals(name,StringComparison.OrdinalIgnoreCase)) {var start=new ProcessStartInfo(path){UseShellExecute=true};start.ArgumentList.Add(url);Process.Start(start);return;}
   }
  }
  Process.Start(new ProcessStartInfo(url){UseShellExecute=true});
 }
 private static SolidColorBrush Brush(string value)=>(SolidColorBrush)new BrushConverter().ConvertFromString(value)!;
 private static TextBlock Text(string value, string color, double size = 14) => new()
 {
  Text = value, Foreground = Brush(color), FontSize = size, LineHeight = 21,
  TextWrapping = TextWrapping.Wrap, VerticalAlignment = VerticalAlignment.Center
 };
}
