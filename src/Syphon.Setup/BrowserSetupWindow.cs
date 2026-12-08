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
  Width = Math.Min(502, SystemParameters.WorkArea.Width - 32);
  Height = Math.Min(460, SystemParameters.WorkArea.Height - 32);
  WindowStartupLocation = WindowStartupLocation.CenterOwner;
  ResizeMode = ResizeMode.NoResize;
  WindowStyle = WindowStyle.None;
  AllowsTransparency = true;
  Background = Brushes.Transparent;
  FontFamily = new FontFamily(new Uri("pack://application:,,,/"), "./Fonts/#Chivo Cleanup");
  FontSize = 14;
  Foreground = Brush("#EEEAF2");

  var layout = new DockPanel();
  var surface = new Grid();
  var grain = new System.Windows.Media.Imaging.BitmapImage(new Uri("pack://application:,,,/Syphon.Setup;component/Brand/browser-setup-grain.png"));
  surface.Children.Add(new Border
  {
   CornerRadius = new CornerRadius(23), IsHitTestVisible = false,
   Background = new ImageBrush(grain)
   {
    Opacity = 0.07, TileMode = TileMode.Tile, ViewportUnits = BrushMappingMode.Absolute,
    Viewport = new Rect(0, 0, grain.PixelWidth, grain.PixelHeight)
   }
  });
  surface.Children.Add(layout);
  Content = new Border
  {
   CornerRadius = new CornerRadius(24), BorderThickness = new Thickness(1),
   BorderBrush = Brush("#505057"), Background = Gradient("#29292C", "#202022"), Child = surface
  };
  var chrome = new DockPanel { Height = 56, Margin = new Thickness(16, 0, 16, 0) };
  var close = Action("Close", 34, 32, 8, woven: true);
  close.Background = Brushes.Transparent;
  close.BorderThickness = new Thickness(0);
  close.Padding = new Thickness(0);
  close.VerticalAlignment = VerticalAlignment.Center;
  System.Windows.Automation.AutomationProperties.SetName(close, "Close");
  var glyph = new Canvas { Width = 20, Height = 20 };
  glyph.Children.Add(new System.Windows.Shapes.Path
  {
   Data = Geometry.Parse("M3.75,3.75 L16.25,16.25 M16.25,3.75 L3.75,16.25"),
   Stroke = Foreground, StrokeThickness = 1.875
  });
  close.Content = glyph;
  close.Click += (_, _) => Close();
  DockPanel.SetDock(close, Dock.Right);
  chrome.Children.Add(close);

  var brand = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
  brand.Children.Add(new Image
  {
   Source = new System.Windows.Media.Imaging.BitmapImage(new Uri("pack://application:,,,/Syphon.Setup;component/Brand/cleanup-reference.png")),
   Width = 26, Height = 24
  });
  var caption = Text("Browser setup", "#EEEAF2");
  caption.FontFamily = new FontFamily(new Uri("pack://application:,,,/"), "./Fonts/#Chivo Cleanup Header");
  caption.Margin = new Thickness(9, 0, 0, 0);
  brand.Children.Add(caption);
  chrome.Children.Add(brand);
  chrome.MouseLeftButtonDown += (_, e) => { if (e.LeftButton == System.Windows.Input.MouseButtonState.Pressed) DragMove(); };
  DockPanel.SetDock(chrome, Dock.Top);
  layout.Children.Add(chrome);

  var panel = new StackPanel { Margin = new Thickness(20, 12, 20, 0) };
  layout.Children.Add(new ScrollViewer { Content = panel, VerticalScrollBarVisibility = ScrollBarVisibility.Auto });
  var heading = Text("Choose your browser", "#EEEAF2");
  heading.FontWeight = FontWeights.Bold;
  panel.Children.Add(heading);

  var browsers = new System.Windows.Controls.Primitives.UniformGrid { Columns = 2 };
  panel.Children.Add(new SetupWovenWell
  {
   CornerRadius = new CornerRadius(12), Padding = new Thickness(5),
   Margin = new Thickness(0, 8, 0, 12), Child = browsers
  });
  var chromeButton = Action("Chrome", double.NaN, 39, 8);
  var edgeButton = Action("Edge", double.NaN, 39, 8);
  chromeButton.FontSize = edgeButton.FontSize = 14;
  chromeButton.Margin = new Thickness(0, 0, 2.5, 0);
  edgeButton.Margin = new Thickness(2.5, 0, 0, 0);
  browsers.Children.Add(chromeButton);
  browsers.Children.Add(edgeButton);
  var address = Text("", "#C2BAFF", 13);
  address.FontFamily = new FontFamily("Consolas");
  var status = Text("", "#C5BDCE", 12);
  status.Visibility = Visibility.Collapsed;
  var selectedEdge = false;
  void SelectBrowser(bool edge)
  {
   selectedEdge = edge;
   address.Text = edge ? "edge://extensions" : "chrome://extensions";
   var selected = Gradient("#353539", "#252529");
   chromeButton.Background = edge ? Brushes.Transparent : selected;
   edgeButton.Background = edge ? selected : Brushes.Transparent;
   chromeButton.BorderThickness = new Thickness(0, edge ? 0 : 1, 0, 0);
   edgeButton.BorderThickness = new Thickness(0, edge ? 1 : 0, 0, 0);
  }
  SelectBrowser(false);
  chromeButton.Click += (_, _) => SelectBrowser(false);
  edgeButton.Click += (_, _) => SelectBrowser(true);

  void Report(string message)
  {
   status.Text = message;
   status.Visibility = Visibility.Visible;
  }

  StackPanel Step(string number, string instruction, bool divider = true, double fontSize = 14)
  {
   var row = new DockPanel { Margin = new Thickness(12, 0, 0, 0) };
   var marker = Text(number + ".", "#C5BDCE");
   marker.Width = 16;
   marker.VerticalAlignment = VerticalAlignment.Top;
   marker.Margin = new Thickness(0, 8, 0, 0);
   DockPanel.SetDock(marker, Dock.Left);
   row.Children.Add(marker);
   var content = new StackPanel();
   var copy = Text(instruction, "#C5BDCE", fontSize);
   TextOptions.SetTextFormattingMode(copy, TextFormattingMode.Display);
   content.Children.Add(copy);
   row.Children.Add(new Border
   {
    Child = content, Padding = new Thickness(8), BorderBrush = Brush("#24FFFFFF"),
    BorderThickness = divider ? new Thickness(0, 0, 0, 1) : new Thickness(0)
   });
   panel.Children.Add(row);
   return content;
  }

  var first = Step("1", "Open the extensions page in your browser.");
  var addressRow = new DockPanel { Margin = new Thickness(0, 8, 0, 0) };
  var copyAddress = Action("Copy address");
  copyAddress.Click += (_, _) => Copy(address.Text, "Address copied.");
  DockPanel.SetDock(copyAddress, Dock.Right);
  addressRow.Children.Add(copyAddress);
  addressRow.Children.Add(address);
  first.Children.Add(addressRow);
  Step("2", "Turn on Developer mode.");
  var third = Step("3", "Choose Load unpacked and select the Syphon extension folder.", false, 13);
  var actions = new WrapPanel { Margin = new Thickness(0, 8, 0, 0) };
  third.Children.Add(actions);
  var folder = Path.Combine(root, "extensions");
  var openFolder = Action("Open extension folder");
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
  var copyFolder = Action("Copy folder path");
  copyFolder.Click += (_, _) => Copy(folder, "Folder path copied.");
  actions.Children.Add(openFolder);
  actions.Children.Add(copyFolder);

  void Copy(string value, string confirmation)
  {
   try { Clipboard.SetText(value); Report(confirmation); }
   catch (System.Runtime.InteropServices.ExternalException) { Report("The clipboard is busy. Try again."); }
  }

  var distribution = BrowserDistribution.Load(root);
  if (distribution.ChromeExtensionId is not null || distribution.EdgeExtensionId is not null)
  {
   var store = Action("Open browser store listing");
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
  var back = Action("Back to Setup", double.NaN, 37, 8);
  back.IsCancel = true;
  back.HorizontalAlignment = HorizontalAlignment.Right;
  back.Click += (_, _) => Close();
  panel.Children.Add(new Border
  {
   Child = back, Margin = new Thickness(0, 19, 0, 0), Padding = new Thickness(0, 10, 0, 12),
   BorderBrush = Brush("#24FFFFFF"), BorderThickness = new Thickness(0, 1, 0, 0)
  });
 }

 private static Button Action(string label, double width = double.NaN, double height = 34, int radius = 2, bool woven = false)
 {
  if (!woven)
  {
   return new Button
   {
    Style = (Style)Application.Current.FindResource("LavenderOutline"),
    Content = label, Width = width, Height = height, Padding = new Thickness(10, 0, 10, 0)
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
