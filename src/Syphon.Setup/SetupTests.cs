using System.IO;
using System.IO.Compression;
using System.Text.Json;
using System.Security.Cryptography;
using System.Windows;
namespace Syphon.Setup;
internal static class SetupTests
{
 internal static void Run() {
  var testRoot=Path.Combine(Path.GetTempPath(),"Syphon.Setup.Tests",Guid.NewGuid().ToString("N"));Directory.CreateDirectory(testRoot);
  var progress=new Progress<(double,string)>();
  try {
   var origins = new[] { "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/" };
   using var qtHost = JsonDocument.Parse(InstallEngine.BuildHostSettings(testRoot, origins, qt: true));
   using var classicHost = JsonDocument.Parse(InstallEngine.BuildHostSettings(testRoot, origins, qt: false));
   var qtSettings = qtHost.RootElement;
   Check(qtSettings.GetProperty("desktopPath").GetString() == Path.Combine(testRoot, "app", "Syphon.exe"), "Qt launcher path was incorrect.");
   Check(qtSettings.GetProperty("pipeServerPath").GetString() == Path.Combine(testRoot, "app", "Bridge.exe"), "Qt bridge was not pinned.");
   var arguments = qtSettings.GetProperty("desktopArguments");
   Check(arguments[0].GetString() == "--browser-pipe" && arguments[1].GetString() == qtSettings.GetProperty("pipeName").GetString(), "Qt launcher and host use different pipes.");
   Check(qtSettings.GetProperty("allowedOrigins")[0].GetString() == origins[0], "Qt host lost the extension allowlist.");
   Check(!classicHost.RootElement.TryGetProperty("pipeServerPath", out _), "Classic host settings changed.");
   Check(InstallEngine.DefaultRoot==Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles),"Syphon"),"Default installation must use Program Files.");
   Check(App.IsUninstallInvocation([],@"C:\Program Files\Syphon\Uninstall.exe"),"Direct uninstaller launch was not recognized.");
   Check(App.IsUninstallInvocation(["--uninstall"],"Syphon.Setup.exe"),"Windows uninstall command was not recognized.");
   Check(!App.IsUninstallInvocation([],"Syphon.Setup.exe"),"Normal setup opened removal mode.");
   var helperStart=SetupWindow.CreateUninstallStart(@"C:\Program Files\Syphon-Uninstall-test\Syphon.Uninstall.exe",@"C:\Program Files\Syphon");
   Check(helperStart.WorkingDirectory==@"C:\Program Files\Syphon-Uninstall-test","Removal helper inherits the installation working directory.");
   Check(helperStart.ArgumentList.Count==4&&helperStart.ArgumentList[2]=="--parent-process"&&helperStart.ArgumentList[3]==Environment.ProcessId.ToString(),"Removal helper does not wait for its original process.");
   var removal=new SetupWindow(true);
   try {
    Check(removal.Title=="Uninstall Syphon","Removal must not open with the installer title.");
    Check(removal.FindName("UninstallPanel") is System.Windows.Controls.StackPanel {Visibility:System.Windows.Visibility.Visible},"Removal confirmation is missing.");
    Check(removal.FindName("LocationPanel") is System.Windows.Controls.StackPanel {Visibility:System.Windows.Visibility.Collapsed},"Uninstall shows installation location controls.");
    removal.CompleteRemoval();
    Check(((System.Windows.Controls.TextBlock)removal.FindName("Heading")).Text=="Syphon has been removed","Removal completion is not acknowledged.");
    Check((string)((System.Windows.Controls.Button)removal.FindName("Next")).Content=="Close","Removal completion has no Close action.");
   }finally{removal.Close();}
   var wizard=new SetupWindow();
   try {
    typeof(SetupWindow).GetMethod("ShowStep",System.Reflection.BindingFlags.Instance|System.Reflection.BindingFlags.NonPublic)!.Invoke(wizard,[4]);
    Check(wizard.FindName("OpenSyphon") is System.Windows.Controls.Button {Visibility:System.Windows.Visibility.Visible},"Completion must offer an Open Syphon button.");
    typeof(SetupWindow).GetMethod("ShowStep",System.Reflection.BindingFlags.Instance|System.Reflection.BindingFlags.NonPublic)!.Invoke(wizard,[3]);
    Check((string)((System.Windows.Controls.Button)wizard.FindName("Next")).Content!="Finish","Browser setup must precede Finish.");
    Check(wizard.FindName("BrowserPanel") is System.Windows.Controls.StackPanel { Visibility: System.Windows.Visibility.Visible },"Browser instructions must be visible after installation.");
    var next=(System.Windows.Controls.Button)wizard.FindName("Next");Check(!next.IsEnabled,"Continuing requires an explicit browser setup choice.");
    next.RaiseEvent(new System.Windows.RoutedEventArgs(System.Windows.Controls.Button.ClickEvent));
    Check((string)next.Content!="Finish","Programmatic Continue bypassed the mandatory choice.");
    var choice=(System.Windows.Controls.RadioButton)wizard.FindName("SkipBrowser");choice.IsChecked=true;
    Check(next.IsEnabled,"Explicit skip did not enable Continue.");
    next.RaiseEvent(new System.Windows.RoutedEventArgs(System.Windows.Controls.Button.ClickEvent));
    Check((string)next.Content=="Finish","Explicit choice did not reach Finish.");
    var open=(System.Windows.Controls.Button)wizard.FindName("OpenSyphon");
    wizard.LaunchInstalledApp=_=>throw new IOException("Launch test failure");
    open.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Button.ClickEvent));
    Check(open.IsEnabled&&wizard.FindName("Error") is System.Windows.Controls.TextBlock {Visibility:Visibility.Visible,Text:"Launch test failure"},"Launch failure must remain visible and retryable.");
    var launched=false;wizard.LaunchInstalledApp=_=>launched=true;
    open.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Button.ClickEvent));
    Check(launched&&!open.IsEnabled,"Open Syphon did not invoke the launch action exactly once.");
   } finally {wizard.Close();}
   SetupMaintenanceTests.Run(testRoot);
   var target=Path.Combine(testRoot,"Application");
   using(var stream=Fixture())InstallEngine.Install(stream,target,false,false,progress,CancellationToken.None,false);
   Check(File.Exists(Path.Combine(target,"app","Syphon.exe")),"Install did not publish files.");
   string? openedPath=null,openedDirectory=null;
   SetupAppLauncher.Open(target,(path,directory)=>{openedPath=path;openedDirectory=directory;});
   Check(openedPath==Path.Combine(target,"app","Syphon.exe")&&openedDirectory==Path.Combine(target,"app"),"Launch must target the owned installation without shell command quoting.");
   var missingTarget=Path.Combine(testRoot,"not-installed");
   var rejected=false;try{SetupAppLauncher.Open(missingTarget,(_,_)=>throw new Exception("Unowned target launched"));}catch(IOException){rejected=true;}
   Check(rejected,"Launch accepted an unowned installation.");
   Check(InstallEngine.ReadReceipt(target+Path.DirectorySeparatorChar).Product==InstallEngine.Product,"Uninstaller folder trailing separator was rejected.");
   Check(!InstallEngine.ReadReceipt(target).Browser,"Browser integration must remain off until chosen.");
   InstallEngine.EnableBrowserIntegration(target,false);
   Check(InstallEngine.ReadReceipt(target).Browser,"Explicit connection choice did not persist.");
   File.WriteAllText(Path.Combine(target,"user-kept.txt"),"preserve");
   using(var stream=Fixture())InstallEngine.Install(stream,target,false,false,progress,CancellationToken.None,false);
   Check(Directory.EnumerateDirectories(testRoot,".Syphon-previous-*").Any(p=>File.Exists(Path.Combine(p,"user-kept.txt"))),"Upgrade erased an unknown file.");
   File.WriteAllText(Path.Combine(target,"keep.txt"),"preserve");
   // Reproduce Windows denying removal while the original process still owns an installed executable and working directory.
   var ready=Path.Combine(testRoot,"parent-ready");
   static string PsQuote(string value)=>"'"+value.Replace("'","''")+"'";
   var holderStart=new System.Diagnostics.ProcessStartInfo(Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.System),@"WindowsPowerShell\v1.0\powershell.exe")){UseShellExecute=false,CreateNoWindow=true,WorkingDirectory=target};
   holderStart.ArgumentList.Add("-NoProfile");holderStart.ArgumentList.Add("-NonInteractive");holderStart.ArgumentList.Add("-Command");
   holderStart.ArgumentList.Add("$held=[IO.File]::Open("+PsQuote(Path.Combine(target,"app","Syphon.exe"))+",'Open','Read','Read'); [IO.File]::WriteAllText("+PsQuote(ready)+",'ready'); Start-Sleep -Seconds 2; $held.Dispose()");
   using(var holder=System.Diagnostics.Process.Start(holderStart)!) {
    try {
     var deadline=DateTime.UtcNow.AddSeconds(10);while(!File.Exists(ready)&&DateTime.UtcNow<deadline&&!holder.HasExited)System.Threading.Thread.Sleep(20);
     Check(File.Exists(ready),"Could not create the original uninstaller lock fixture.");
     var locked=false;try{File.Delete(Path.Combine(target,"app","Syphon.exe"));}catch(IOException){locked=true;}
     Check(locked,"Fixture did not reproduce a locked installation file.");
     SetupWindow.WaitForUninstallerExit(holder.Id);Check(holder.HasExited,"Removal started before the original process exited.");
     InstallEngine.Uninstall(target,false);
    } finally {if(!holder.HasExited)holder.Kill();}
   }
   Check(File.Exists(Path.Combine(target,"keep.txt")),"Uninstall erased an unknown file.");
   Check(!File.Exists(Path.Combine(target,"app","Syphon.exe")),"Uninstall retained owned files.");
   using(var corrupt=Fixture(true)) {try{InstallEngine.Install(corrupt,Path.Combine(testRoot,"Corrupt"),false,false,progress,CancellationToken.None,false);throw new Exception("Corruption accepted.");}catch(InvalidDataException){}}
   Check(!Directory.Exists(Path.Combine(testRoot,"Corrupt")),"Corruption left a published installation.");
   try{_=InstallEngine.SafePath(testRoot,"../escape");throw new Exception("Traversal accepted.");}catch(InvalidDataException){}
   using(var cancelled=Fixture()){using var c=new CancellationTokenSource();c.Cancel();try{InstallEngine.Install(cancelled,Path.Combine(testRoot,"Cancelled"),false,false,progress,c.Token,false);throw new Exception("Cancellation ignored.");}catch(OperationCanceledException){}}
   var occupied=Path.Combine(testRoot,"Occupied");Directory.CreateDirectory(occupied);File.WriteAllText(Path.Combine(occupied,"personal.txt"),"keep");try{InstallEngine.ValidateRoot(occupied);throw new Exception("Unowned directory accepted.");}catch(IOException){}
   var distributionRoot=Path.Combine(testRoot,"Distribution");Directory.CreateDirectory(distributionRoot);
   File.WriteAllText(Path.Combine(distributionRoot,"browser-distribution.json"),"{\"chromeExtensionId\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"edgeExtensionId\":\"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\"}");
   var distribution=BrowserDistribution.Load(distributionRoot);
   Check(distribution.AllowedOrigins("cccccccccccccccccccccccccccccccc").Length==3,"Store IDs were not allowlisted.");
   Check(distribution.StoreUrl(false)=="https://chromewebstore.google.com/detail/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","Incorrect Chrome store URL.");
   File.WriteAllText(Path.Combine(distributionRoot,"browser-distribution.json"),"{\"chromeExtensionId\":\"https://untrusted.test\"}");
   try{BrowserDistribution.Load(distributionRoot);throw new Exception("Invalid store ID accepted.");}catch(InvalidDataException){}
   var log=Environment.GetEnvironmentVariable("SYPHON_SETUP_TEST_REPORT")??Path.Combine(Path.GetTempPath(),"Syphon-setup-tests.txt");File.WriteAllText(log,"PASS: staging, verification, upgrade, unknown-file preservation, uninstall, corrupt package, traversal, cancellation and unowned directory, maintenance discovery, missing-file repair and safe stale-registration cleanup checks.\n");
  } finally {
   var full=Path.GetFullPath(testRoot);if(full.StartsWith(Path.Combine(Path.GetTempPath(),"Syphon.Setup.Tests")+Path.DirectorySeparatorChar,StringComparison.OrdinalIgnoreCase))Directory.Delete(full,true);
  }
 }
 internal static void VerifyPackage(string target) {
  target=Path.TrimEndingDirectorySeparator(Path.GetFullPath(target));
  if(Directory.Exists(target))throw new IOException("Package test requires a new dedicated target.");
  using(var payload=InstallEngine.OpenPayload())InstallEngine.Install(payload,target,false,false,new Progress<(double,string)>(),CancellationToken.None,false);
  if (File.Exists(Path.Combine(target, "app", "Bridge.exe")))
  {
   using var host = JsonDocument.Parse(File.ReadAllText(Path.Combine(target, "host", "host-settings.json")));
   var settings = host.RootElement;
   Check(settings.GetProperty("pipeServerPath").GetString() == Path.Combine(target, "app", "Bridge.exe"), "Installed Qt host must pin the installed bridge.");
   Check(settings.GetProperty("desktopArguments")[1].GetString() == settings.GetProperty("pipeName").GetString(), "Installed Qt launcher and host use different pipes.");
   File.WriteAllText(target + ".report.json", JsonSerializer.Serialize(new { passed = true, checks = "Qt payload extraction, file hashes and installed browser host paths" }));
   return;
  }
  var versions=new Dictionary<string,string>();
  foreach(var tool in new[]{"ffmpeg","ffprobe","yt-dlp","node"}) {
   var start=new System.Diagnostics.ProcessStartInfo(Path.Combine(target,"app",".tools","media",tool+".exe"),tool is "ffmpeg" or "ffprobe"?"-version":"--version"){UseShellExecute=false,CreateNoWindow=true,RedirectStandardOutput=true,RedirectStandardError=true};
   using var process=System.Diagnostics.Process.Start(start)!;var output=process.StandardOutput.ReadToEnd();var error=process.StandardError.ReadToEnd();if(!process.WaitForExit(30000)||process.ExitCode!=0)throw new IOException(tool+" could not run: "+error);versions[tool]=output.Split('\n')[0];
  }
  File.WriteAllText(target+".report.json",JsonSerializer.Serialize(new{passed=true,checks="Full payload extraction, file hashes, native media tool execution, generated installed paths",versions},new JsonSerializerOptions{WriteIndented=true}));
 }
 internal static void VerifyDesktopLaunch(string target) {
  target=Path.GetFullPath(target);if(Directory.Exists(target))throw new IOException("Launch probe requires a new dedicated target.");
  Directory.CreateDirectory(target);var report=Path.Combine(target,"desktop-token.json");
  var code="$p=[Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent());@{user=[Security.Principal.WindowsIdentity]::GetCurrent().Name;elevated=$p.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)}|ConvertTo-Json|Set-Content -LiteralPath '"+report.Replace("'","''")+"' -Encoding UTF8";
  var executable=Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.System),"WindowsPowerShell","v1.0","powershell.exe");
  var command="\""+executable+"\" -NoProfile -NonInteractive -WindowStyle Hidden -EncodedCommand "+Convert.ToBase64String(System.Text.Encoding.Unicode.GetBytes(code));
  var script=Path.Combine(target,"probe.vbs");File.WriteAllText(script,"CreateObject(\"WScript.Shell\").Run \""+command.Replace("\"","\"\"")+"\", 0, True",System.Text.Encoding.ASCII);
  SetupAppLauncher.ExecuteFromDesktop(script,target);
  var timeout=DateTime.UtcNow.AddSeconds(30);while(!File.Exists(report)){if(DateTime.UtcNow>=timeout)throw new IOException("Desktop launch probe did not finish.");Thread.Sleep(100);}
  JsonDocument? value=null;while(value is null){try{value=JsonDocument.Parse(File.ReadAllText(report));}catch(IOException){if(DateTime.UtcNow>=timeout)throw;Thread.Sleep(100);}catch(JsonException){if(DateTime.UtcNow>=timeout)throw;Thread.Sleep(100);}}
  using(value){Check(!value.RootElement.GetProperty("elevated").GetBoolean(),"Desktop launch inherited administrator rights.");}
 }
 internal static SetupWindow WelcomePreview() {
  var window=new SetupWindow();
  ((System.Windows.Controls.ListBox)window.FindName("InstallationList")).ItemsSource=Array.Empty<InstallReceipt>();
  ((System.Windows.Controls.Button)window.FindName("CleanupButton")).Tag=0;
  typeof(SetupWindow).GetMethod("ShowStep",System.Reflection.BindingFlags.Instance|System.Reflection.BindingFlags.NonPublic)!.Invoke(window,[0]);
  return window;
 }
 internal static void RenderWelcome(string output) {
  var window=WelcomePreview();
  window.Show();window.UpdateLayout();
  if(Math.Abs(window.ActualWidth-520)>1||Math.Abs(window.ActualHeight-440)>1)throw new Exception($"Welcome geometry differs: {window.ActualWidth} x {window.ActualHeight}, requested {window.Width} x {window.Height}.");
  var bitmap=new System.Windows.Media.Imaging.RenderTargetBitmap(520,440,96,96,System.Windows.Media.PixelFormats.Pbgra32);bitmap.Render(window);
  using(var file=File.Create(output)){var encoder=new System.Windows.Media.Imaging.PngBitmapEncoder();encoder.Frames.Add(System.Windows.Media.Imaging.BitmapFrame.Create(bitmap));encoder.Save(file);}
  var host=(System.Windows.Controls.Grid)window.Content;
  var welcome=host.Children.OfType<SetupWelcome>().Single();
  welcome.ContinueAction.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Button.ClickEvent));
  if(((System.Windows.FrameworkElement)window.FindName("LocationPanel")).Visibility!=Visibility.Visible)throw new Exception("Continue did not open Location.");
  window.Close();
 }
 internal static void RenderMaintenanceShell(string output) {
  SetupWindow Create() {
   var window=new SetupWindow();
   var list=(System.Windows.Controls.ListBox)window.FindName("InstallationList");
   list.ItemsSource=new[]{new InstallReceipt(InstallEngine.Product,"0.8.5",@"C:\Program Files\Syphon",Array.Empty<string>(),true,true,MachineWide:true)};
   list.SelectedIndex=0;
   ((System.Windows.Controls.Button)window.FindName("CleanupButton")).Tag=0;
   typeof(SetupWindow).GetMethod("ShowStep",System.Reflection.BindingFlags.Instance|System.Reflection.BindingFlags.NonPublic)!.Invoke(window,[0]);
   window.Show();window.UpdateLayout();return window;
  }
  var window=Create();
  var shell=((System.Windows.Controls.Grid)window.Content).Children.OfType<SetupMaintenanceView>().Single();
  if(shell.InstalledCopies.SelectedItem!=((System.Windows.Controls.ListBox)window.FindName("InstallationList")).SelectedItem)throw new Exception("Maintenance selection was not preserved.");
  var bitmap=new System.Windows.Media.Imaging.RenderTargetBitmap((int)window.ActualWidth,(int)window.ActualHeight,96,96,System.Windows.Media.PixelFormats.Pbgra32);bitmap.Render(window);
  using(var file=File.Create(output)){var encoder=new System.Windows.Media.Imaging.PngBitmapEncoder();encoder.Frames.Add(System.Windows.Media.Imaging.BitmapFrame.Create(bitmap));encoder.Save(file);}
  shell.RepairButton.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Button.ClickEvent));
  if(((System.Windows.Controls.StackPanel)window.FindName("LocationPanel")).Visibility!=Visibility.Visible||(string)((System.Windows.Controls.Button)window.FindName("Next")).Content!="Repair")throw new Exception("Repair action did not reach its review step.");
  window.Close();
  window=Create();shell=((System.Windows.Controls.Grid)window.Content).Children.OfType<SetupMaintenanceView>().Single();
  shell.ContinueAction.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Button.ClickEvent));
  if((string)((System.Windows.Controls.Button)window.FindName("Next")).Content!="Upgrade / reinstall")throw new Exception("Continue did not select upgrade.");
  window.Close();
  window=Create();shell=((System.Windows.Controls.Grid)window.Content).Children.OfType<SetupMaintenanceView>().Single();
  shell.UninstallButton.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Button.ClickEvent));
  if(((System.Windows.Controls.StackPanel)window.FindName("UninstallPanel")).Visibility!=Visibility.Visible)throw new Exception("Uninstall did not open confirmation.");
  var confirmation=((System.Windows.Controls.Grid)window.Content).Children.OfType<SetupUninstallView>().Single();
  Check(confirmation.Visibility==Visibility.Visible,"The native uninstall confirmation is hidden.");
  var selectedCopy=shell.InstalledCopies.SelectedItem;
  confirmation.CancelAction.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Button.ClickEvent));
  Check(shell.Visibility==Visibility.Visible && confirmation.Visibility==Visibility.Collapsed
   && selectedCopy is not null && Equals(selectedCopy,shell.InstalledCopies.SelectedItem),
   "Cancel did not restore maintenance and its selected installation.");
  window.Close();
 }
 internal static void RenderUninstall(string output, bool result = false)
 {
  var window = new SetupWindow(true);
  if (result) window.CompleteRemoval();
  window.Show();
  window.UpdateLayout();
  var view = ((System.Windows.Controls.Grid)window.Content).Children.OfType<SetupUninstallView>().Single();
  Check(view.IsVisible && (result ? view.Result.IsVisible : view.RemoveAction.IsVisible && view.RemoveAction.IsEnabled),
   "The requested uninstall state did not open.");
  var bitmap = new System.Windows.Media.Imaging.RenderTargetBitmap(
   (int)window.ActualWidth, (int)window.ActualHeight, 96, 96, System.Windows.Media.PixelFormats.Pbgra32);
  bitmap.Render(window);
  using var file = File.Create(output);
  var encoder = new System.Windows.Media.Imaging.PngBitmapEncoder();
  encoder.Frames.Add(System.Windows.Media.Imaging.BitmapFrame.Create(bitmap));
  encoder.Save(file);
  bool closed = false;
  window.Closed += (_, _) => closed = true;
  (result ? view.FinishAction : view.CancelAction).RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Button.ClickEvent));
  Check(closed, "Cancel did not close the standalone uninstall confirmation.");
 }
 internal static void RenderBrowser(string root,string output) {
  var window=new BrowserSetupWindow(root);window.Show();window.UpdateLayout();
  static IEnumerable<DependencyObject> Descendants(DependencyObject element)
  {
   for (int i = 0; i < System.Windows.Media.VisualTreeHelper.GetChildrenCount(element); i++)
   {
    var child = System.Windows.Media.VisualTreeHelper.GetChild(element, i);
    yield return child;
    foreach (var descendant in Descendants(child)) yield return descendant;
   }
  }
  var controls = Descendants(window).ToArray();
  var address = controls.OfType<System.Windows.Controls.TextBlock>().Single(text => text.Text == "chrome://extensions");
  foreach (var (label, expected) in new[] { ("Edge", "edge://extensions"), ("Chrome", "chrome://extensions") })
  {
   var option = controls.OfType<System.Windows.Controls.Button>().Single(button => Equals(button.Content, label));
   option.RaiseEvent(new RoutedEventArgs(System.Windows.Controls.Button.ClickEvent));
   Check(address.Text == expected, $"Selecting {label} did not update the extensions address.");
  }

  var bitmap=new System.Windows.Media.Imaging.RenderTargetBitmap((int)window.ActualWidth,(int)window.ActualHeight,96,96,System.Windows.Media.PixelFormats.Pbgra32);bitmap.Render(window);
  Directory.CreateDirectory(Path.GetDirectoryName(Path.GetFullPath(output))!);using var file=File.Create(output);var encoder=new System.Windows.Media.Imaging.PngBitmapEncoder();encoder.Frames.Add(System.Windows.Media.Imaging.BitmapFrame.Create(bitmap));encoder.Save(file);window.Close();
 }
 internal static MemoryStream Fixture(bool corrupt=false) {
  var files=new Dictionary<string,byte[]> { ["app/Syphon.exe"]=[1,2,3], ["host/Syphon.NativeHost.exe"]=[4,5,6], ["Uninstall.exe"]=[7,8], ["extensions/manifest.json"]=System.Text.Encoding.UTF8.GetBytes("{\"key\":\"AQIDBA==\"}") };
  var manifest=new PackageManifest("0.1.0-test",files.ToDictionary(k=>k.Key,k=>new PackageFile(k.Value.Length,Convert.ToHexString(SHA256.HashData(k.Value)))));
  var stream=new MemoryStream();using(var zip=new ZipArchive(stream,ZipArchiveMode.Create,true)) {
   foreach(var pair in files){using var output=zip.CreateEntry(pair.Key).Open();output.Write(corrupt&&pair.Key=="app/Syphon.exe"?[9,9,9]:pair.Value);}
   using var json=zip.CreateEntry("release-manifest.json").Open();JsonSerializer.Serialize(json,manifest);
  }
  stream.Position=0;return stream;
 }
 private static void Check(bool value,string error){if(!value)throw new Exception(error);}
}
