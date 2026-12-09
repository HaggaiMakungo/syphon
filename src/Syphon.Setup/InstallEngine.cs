using System.IO;
using System.IO.Compression;
using System.Security.Cryptography;
using System.Text.Json;
using System.Diagnostics;
using System.Reflection;
using Microsoft.Win32;

namespace Syphon.Setup;
internal sealed record PackageFile(long Length, string Sha256);
internal sealed record PackageManifest(string Version, Dictionary<string, PackageFile> Files, Dictionary<string,string>? Aliases=null);
internal sealed record InstallReceipt(string Product, string Version, string Root, string[] Files, bool Browser, bool DesktopShortcut, bool MachineWide=false);
internal static class InstallEngine
{
 internal const string Product="Syphon.Desktop", Marker=".syphon-install.json";
 internal static string DefaultRoot => Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles),"Syphon");
 internal static Stream OpenPayload() => PackagePayload.Open();
 internal static string SafePath(string root,string relative) {
  if(string.IsNullOrWhiteSpace(relative)||relative.Contains('\\')||relative.Contains(':')||relative.Split('/').Any(p=>p is "" or "." or "..")||Path.IsPathRooted(relative)) throw new InvalidDataException("The package contains an unsafe path.");
  var path=Path.GetFullPath(Path.Combine(root,relative.Replace('/',Path.DirectorySeparatorChar)));
  if(!path.StartsWith(Path.TrimEndingDirectorySeparator(Path.GetFullPath(root))+Path.DirectorySeparatorChar,StringComparison.OrdinalIgnoreCase)) throw new InvalidDataException("Package path escaped its destination.");
  return path;
 }
 internal static void NoLinks(string path) {
  for(var d=new DirectoryInfo(path);d is not null;d=d.Parent)
   if(d.Exists&&(d.Attributes&FileAttributes.ReparsePoint)!=0) throw new IOException("Choose a folder without symbolic links or directory junctions.");
 }
 internal static string ValidateRoot(string value) {
  if(!Path.IsPathFullyQualified(value)||value.StartsWith("\\\\",StringComparison.Ordinal)) throw new IOException("Choose a full path on a local drive.");
  var root=Path.TrimEndingDirectorySeparator(Path.GetFullPath(value));
  if(Path.GetPathRoot(root)==root||root.Length<8) throw new IOException("Choose a dedicated application folder.");
  NoLinks(root);
  var data=Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),"Syphon");
  if(root.Equals(data,StringComparison.OrdinalIgnoreCase)||data.StartsWith(root+Path.DirectorySeparatorChar,StringComparison.OrdinalIgnoreCase)||root.StartsWith(data+Path.DirectorySeparatorChar,StringComparison.OrdinalIgnoreCase)) throw new IOException("The application cannot be installed in its history and settings folder.");
  if(Directory.Exists(root)&&Directory.EnumerateFileSystemEntries(root).Any()) ReadReceipt(root);
  return root;
 }
 internal static InstallReceipt ReadReceipt(string root) {
  root=Path.TrimEndingDirectorySeparator(Path.GetFullPath(root));
  var receiptPath=Path.Combine(root,Marker);
  if(!File.Exists(receiptPath)) throw new IOException("Setup cannot verify this folder as an existing Syphon installation. Choose a new or empty folder inside Program Files.");
  var receipt=JsonSerializer.Deserialize<InstallReceipt>(File.ReadAllText(receiptPath))??throw new IOException("This folder is not an owned Syphon installation.");
  if(receipt.Product!=Product||!string.Equals(Path.TrimEndingDirectorySeparator(Path.GetFullPath(receipt.Root)),root,StringComparison.OrdinalIgnoreCase)) throw new IOException("Choose an empty folder or an existing Syphon installation.");
  foreach(var file in receipt.Files) _=SafePath(root,file);
  return receipt;
 }
 internal static void CheckRunning(string root) {
  if(RunningProcesses(root).Count!=0)
   throw new IOException("Syphon is still running. Select Close Syphon, then retry. Your downloads and history will be preserved.");
 }
 private static List<int> RunningProcesses(string root) {
  var running=new List<int>();
  var prefix=Path.TrimEndingDirectorySeparator(root)+Path.DirectorySeparatorChar;
  foreach(var name in new[]{"Syphon","Syphon.NativeHost","qml","Bridge"}) {
   foreach(var process in Process.GetProcessesByName(name)) {
    using(process) {
     string? executable;
     try { executable=process.MainModule?.FileName; }
     catch(InvalidOperationException) { continue; } // The process exited during enumeration.
     catch(System.ComponentModel.Win32Exception) when(name is "qml" or "Bridge") {
      // These generic process names are shared by unrelated applications.
      continue;
     }
     if(executable?.StartsWith(prefix,StringComparison.OrdinalIgnoreCase)==true)
      running.Add(process.Id);
    }
   }
  }
  return running;
 }
 internal static async Task CloseRunningAsync(string root,CancellationToken token) {
  root=ValidateRoot(root);
  var running=RunningProcesses(root);
  if(running.Count==0)return;
  _=ReadReceipt(root);
  if(!SetupMaintenance.ProtectedRoot(root))throw new IOException("Close Syphon from the system tray before changing this installation.");
  var hash=SHA256.HashData(System.Text.Encoding.UTF8.GetBytes(root.ToUpperInvariant()));
  var pipe="Syphon.Qt."+Convert.ToHexStringLower(hash)[..24];
  if(EventWaitHandle.TryOpenExisting(@"Local\Syphon.Qt.SetupClose."+pipe,out var shutdown)) {
   using(shutdown)shutdown.Set();
  } else {
   await Task.Run(()=>LegacyShutdown.Request(root,running),token);
  }
  for(var attempt=0;attempt<120;attempt++) {
   token.ThrowIfCancellationRequested();
   if(RunningProcesses(root).Count==0)return;
   await Task.Delay(250,token);
  }
  throw new IOException("Syphon is still closing. Wait a moment, then try again.");
 }
 internal static PackageManifest Extract(Stream stream,string root,IProgress<(double,string)> progress,CancellationToken token) {
  using var zip=new ZipArchive(stream,ZipArchiveMode.Read,leaveOpen:true);
  var entry=zip.GetEntry("release-manifest.json")??throw new InvalidDataException("Package manifest missing.");
  if(entry.Length>2_000_000) throw new InvalidDataException("Package manifest is too large.");
  using var manifestStream=entry.Open();var manifest=JsonSerializer.Deserialize<PackageManifest>(manifestStream)??throw new InvalidDataException("Invalid package manifest.");
  var compressed=stream as PackagePayload.ExpandedPayload;
  var aliases=manifest.Aliases??new Dictionary<string,string>();
  if((compressed is null&&aliases.Count!=0)||manifest.Files.Count is 0 or >10000||
     zip.Entries.Count!=manifest.Files.Count+1-aliases.Count-(compressed is null?0:1)) throw new InvalidDataException("Unexpected package contents.");
  long total=0;foreach(var f in manifest.Files.Values) { if(f.Length<0||f.Length>2_000_000_000||f.Sha256.Length!=64) throw new InvalidDataException("Invalid file metadata.");total=checked(total+f.Length); }
  if(total>8_000_000_000) throw new InvalidDataException("Package is too large.");
  var names=new HashSet<string>(StringComparer.OrdinalIgnoreCase);long complete=0;
  foreach(var item in zip.Entries) {
   if(item.FullName=="release-manifest.json") continue;
   token.ThrowIfCancellationRequested();var destination=SafePath(root,item.FullName);
   if(!names.Add(item.FullName)||!manifest.Files.TryGetValue(item.FullName,out var expected)||expected.Length!=item.Length||((item.ExternalAttributes>>16)&0xF000)==0xA000) throw new InvalidDataException("Unexpected or duplicate package file.");
   using var input=item.Open();
   WriteVerified(input,destination,expected);
  }

  if(compressed is not null) {
   const string uninstaller="Uninstall.exe";
   if(!names.Add(uninstaller)||!manifest.Files.TryGetValue(uninstaller,out var expected))
    throw new InvalidDataException("Uninstaller missing or duplicated.");
   using var core=compressed.OpenCore();
   WriteVerified(core,SafePath(root,uninstaller),expected);
  }

  var originals=new HashSet<string>(names,StringComparer.OrdinalIgnoreCase);
  foreach(var (alias,source) in aliases) {
   if(!originals.Contains(source)||!names.Add(alias)||!manifest.Files.TryGetValue(alias,out var expected)||
      !manifest.Files.TryGetValue(source,out var original)||expected!=original)
    throw new InvalidDataException("Invalid duplicate file reference.");
   using var input=File.OpenRead(SafePath(root,source));
   WriteVerified(input,SafePath(root,alias),expected);
  }
  if(names.Count!=manifest.Files.Count)throw new InvalidDataException("Missing package files.");

  void WriteVerified(Stream input,string destination,PackageFile expected) {
   Directory.CreateDirectory(Path.GetDirectoryName(destination)!);
   using var output=new FileStream(destination,FileMode.CreateNew,FileAccess.Write,FileShare.None);
   using var hash=IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
   var buffer=new byte[131072];long written=0;int read;
   while((read=input.Read(buffer))!=0) {
    token.ThrowIfCancellationRequested();written+=read;
    if(written>expected.Length)throw new InvalidDataException("Package length mismatch.");
    output.Write(buffer,0,read);hash.AppendData(buffer,0,read);complete+=read;
    progress.Report((total==0?90:complete*90d/total,"Installing "+Path.GetFileName(destination)));
   }
   output.Flush(true);
   if(written!=expected.Length||!Convert.ToHexString(hash.GetHashAndReset()).Equals(expected.Sha256,StringComparison.OrdinalIgnoreCase))
    throw new InvalidDataException("A package file failed integrity verification. Download a fresh installer.");
  }
  return manifest;
 }
 internal static InstallReceipt Install(Stream payload,string destination,bool browser,bool desktop,IProgress<(double,string)> progress,CancellationToken token,bool integrate=true) {
  var root=ValidateRoot(destination);
  if(integrate) {
   var programs=Path.TrimEndingDirectorySeparator(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles));
   if(!root.StartsWith(programs+Path.DirectorySeparatorChar,StringComparison.OrdinalIgnoreCase))throw new IOException("Choose an installation folder inside Program Files for this all-user installation.");
  }
  CheckRunning(root);
  var parent=Path.GetDirectoryName(root)!;Directory.CreateDirectory(parent);
  var stage=Path.Combine(parent,".Syphon-stage-"+Guid.NewGuid().ToString("N"));
  var backup=Path.Combine(parent,".Syphon-previous-"+Guid.NewGuid().ToString("N"));
  Directory.CreateDirectory(stage);bool switched=false,backed=false;
  Action? undo=null;
  try {
   var manifest=Extract(payload,stage,progress,token);
   if (File.Exists(Path.Combine(root, Marker)))
    RequireMatchingEdition(ReadReceipt(root), manifest);
   foreach(var file in new[]{"app/Syphon.exe","host/Syphon.NativeHost.exe","Uninstall.exe","extensions/manifest.json"}) if(!File.Exists(SafePath(stage,file))) throw new InvalidDataException("The package is incomplete.");
   var files=manifest.Files.Keys.ToList();
   var extension=JsonDocument.Parse(File.ReadAllText(Path.Combine(stage,"extensions","manifest.json")));
   using(extension) {
    var key=extension.RootElement.GetProperty("key").GetString()!;
    var id=string.Concat(SHA256.HashData(Convert.FromBase64String(key)).Take(16).SelectMany(b=>new[]{(char)('a'+(b>>4)),(char)('a'+(b&15))}));
    var origins=BrowserDistribution.Load(stage).AllowedOrigins(id);
    File.WriteAllText(Path.Combine(stage,"host","host-settings.json"),BuildHostSettings(root, origins,
        manifest.Files.ContainsKey("app/Bridge.exe")));
    File.WriteAllText(Path.Combine(stage,"host","com.syphon.downloads.json"),JsonSerializer.Serialize(new{name="com.syphon.downloads",description="Syphon browser connection",path=Path.Combine(root,"host","Syphon.NativeHost.exe"),type="stdio",allowed_origins=origins}));
    files.AddRange(["host/host-settings.json","host/com.syphon.downloads.json"]);
   }
   var receipt=new InstallReceipt(Product,manifest.Version,root,files.ToArray(),browser,desktop,MachineWide:true);
   File.WriteAllText(Path.Combine(stage,Marker),JsonSerializer.Serialize(receipt));
   token.ThrowIfCancellationRequested();CheckRunning(root);NoLinks(root);
   if(Directory.Exists(root)) { Directory.Move(root,backup);backed=true; }
   Directory.Move(stage,root);switched=true;
   if(integrate) undo=WindowsIntegration.Register(receipt);
   progress.Report((100,"Syphon is installed."));
   if(backed) { try { if(File.Exists(Path.Combine(backup,Marker))) RemoveOwnedFiles(backup,ReadReceiptForBackup(backup,root)); else if(!Directory.EnumerateFileSystemEntries(backup).Any())Directory.Delete(backup); } catch { /* Preserve the old copy if cleanup cannot finish. */ } }
   return receipt;
  } catch {
   undo?.Invoke();
   if(switched) { var failed=ReadReceipt(root);RemoveOwnedFiles(root,failed); }
   if(backed&&!Directory.Exists(root)) Directory.Move(backup,root);
   throw;
  } finally { if(Directory.Exists(stage)) DeleteStage(stage,parent); }
 }
 internal static string BuildHostSettings(string root, string[] origins, bool qt)
 {
  var desktopPath = Path.Combine(root, "app", "Syphon.exe");
  if (!qt)
   return JsonSerializer.Serialize(new { desktopPath, allowedOrigins = origins });

  var hash = SHA256.HashData(System.Text.Encoding.UTF8.GetBytes(root.ToUpperInvariant()));
  var pipeName = "Syphon.Qt." + Convert.ToHexStringLower(hash)[..24];
  return JsonSerializer.Serialize(new
  {
   desktopPath,
   allowedOrigins = origins,
   pipeServerPath = Path.Combine(root, "app", "Bridge.exe"),
   pipeName,
   desktopArguments = new[] { "--browser-pipe", pipeName, "--background" }
  });
 }
 private static InstallReceipt ReadReceiptForBackup(string backup,string original) {
  var value=JsonSerializer.Deserialize<InstallReceipt>(File.ReadAllText(Path.Combine(backup,Marker)))!;
  if(value.Product!=Product||value.Root!=original)throw new IOException("Unrecognized backup.");return value;
 }
 private static void DeleteStage(string stage,string parent) {
  if(Path.GetDirectoryName(Path.GetFullPath(stage))!=Path.GetFullPath(parent)||!Path.GetFileName(stage).StartsWith(".Syphon-stage-",StringComparison.Ordinal)) throw new IOException("Invalid staging cleanup target.");
  NoLinks(stage);foreach(var file in Directory.EnumerateFiles(stage,"*",SearchOption.AllDirectories)) { NoLinks(Path.GetDirectoryName(file)!);if((File.GetAttributes(file)&FileAttributes.ReparsePoint)!=0)throw new IOException("Unexpected link in staging."); }
  Directory.Delete(stage,true);
 }
 internal static void RequireMatchingEdition(InstallReceipt receipt, PackageManifest manifest) {
  if (receipt.Files.Contains("app/qml.exe", StringComparer.OrdinalIgnoreCase) != manifest.Files.ContainsKey("app/qml.exe"))
   throw new IOException("This installer is for a different Syphon desktop edition. The existing installation was left intact.");
 }
 internal static void RemoveOwnedFiles(string root,InstallReceipt receipt,Action? beforeFinalize=null) {
  NoLinks(root);
  var files=receipt.Files.Select(relative=>SafePath(root,relative)).ToArray();
  var uninstaller=SafePath(root,"Uninstall.exe");
  foreach(var file in files){
   NoLinks(Path.GetDirectoryName(file)!);
   if(!File.Exists(file))continue;
   var attributes=File.GetAttributes(file);
   if((attributes&FileAttributes.ReparsePoint)!=0)throw new IOException("Unexpected link in installation.");
   if(beforeFinalize is not null){
    if((attributes&FileAttributes.ReadOnly)!=0)throw new IOException($"Setup cannot remove the read-only file {Path.GetFileName(file)}. Clear its read-only flag, then retry.");
    using var unused=File.Open(file,FileMode.Open,FileAccess.Read,FileShare.None);
   }
  }
  foreach(var file in files.Where(file=>!file.Equals(uninstaller,StringComparison.OrdinalIgnoreCase)))File.Delete(file);
  beforeFinalize?.Invoke();
  if(files.Contains(uninstaller,StringComparer.OrdinalIgnoreCase))File.Delete(uninstaller);
  File.Delete(Path.Combine(root,Marker));
  // Only remove known empty directories, never an unknown user file or recursive tree.
  var dirs=receipt.Files.Select(f=>Path.GetDirectoryName(SafePath(root,f))).OfType<string>().SelectMany(d=>Ancestors(d,root)).Distinct(StringComparer.OrdinalIgnoreCase).OrderByDescending(p=>p.Length);
  foreach(var dir in dirs)if(Directory.Exists(dir)&&!Directory.EnumerateFileSystemEntries(dir).Any())Directory.Delete(dir);
  if(Directory.Exists(root)&&!Directory.EnumerateFileSystemEntries(root).Any())Directory.Delete(root);
 }
 private static IEnumerable<string> Ancestors(string path,string root) {for(var d=path;d.Length>root.Length;d=Path.GetDirectoryName(d)!)yield return d;}
 internal static void EnableBrowserIntegration(string root,bool integrate=true) {
  var receipt=ReadReceipt(root);if(receipt.Browser)return;
  var updated=receipt with { Browser=true };Action? undo=null;
  var pending=Path.Combine(root,Marker+".tmp");
  try {
   if(integrate)undo=WindowsIntegration.Register(updated);
   File.WriteAllText(pending,JsonSerializer.Serialize(updated));File.Move(pending,Path.Combine(root,Marker),true);
  }catch{undo?.Invoke();throw;}
  finally{if(File.Exists(pending))File.Delete(pending);}
 }
 internal static void Uninstall(string root,bool integrate=true) {root=Path.TrimEndingDirectorySeparator(Path.GetFullPath(root));var receipt=ReadReceipt(root);CheckRunning(root);NoLinks(root);RemoveOwnedFiles(root,receipt,integrate?()=>WindowsIntegration.Remove(receipt):null);}
}
