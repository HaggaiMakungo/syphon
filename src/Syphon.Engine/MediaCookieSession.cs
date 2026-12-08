using System.Globalization;
using System.Security.AccessControl;
using System.Security.Principal;
using System.Text;
using Syphon.Core;

namespace Syphon.Engine;

/// <summary>Short-lived, scoped cookie input. Secrets never enter tool arguments or task history.</summary>
internal sealed class MediaCookieSession : IDisposable
{
    private readonly string directory;
    internal string Path { get; }
    internal MediaCookieSession(DownloadRequestContext context)
    {
        context.Validate(context.Url);
        directory = System.IO.Path.Combine(System.IO.Path.GetTempPath(), "Syphon-Media-" + Guid.NewGuid().ToString("N"));
        if (OperatingSystem.IsWindows())
        {
            var security = new DirectorySecurity();
            security.SetAccessRuleProtection(true, false);
            var user = WindowsIdentity.GetCurrent().User!;
            security.SetOwner(user);
            security.AddAccessRule(new FileSystemAccessRule(user, FileSystemRights.FullControl,
                InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit, PropagationFlags.None, AccessControlType.Allow));
            new DirectoryInfo(directory).Create(security);
        }
        else Directory.CreateDirectory(directory, UnixFileMode.UserRead | UnixFileMode.UserWrite | UnixFileMode.UserExecute);
        Path = System.IO.Path.Combine(directory, "cookies.txt");
        try
        {
            var text = new StringBuilder("# Netscape HTTP Cookie File\n");
            foreach (var cookie in context.Cookies ?? [])
            {
                if (cookie.Expires is double expires && expires <= DateTimeOffset.UtcNow.ToUnixTimeSeconds()) continue;
                var domain = cookie.Domain.TrimStart('.');
                var expiry = cookie.Expires is double value ? (long)Math.Min(value, 253402300799d) : 0;
                text.Append(cookie.HostOnly ? domain : "." + domain).Append('\t').Append(cookie.HostOnly ? "FALSE" : "TRUE")
                    .Append('\t').Append(cookie.Path).Append('\t').Append(cookie.Secure ? "TRUE" : "FALSE").Append('\t')
                    .Append(expiry.ToString(CultureInfo.InvariantCulture)).Append('\t').Append(cookie.Name).Append('\t').Append(cookie.Value).Append('\n');
            }
            File.WriteAllText(Path, text.ToString(), new UTF8Encoding(false));
        }
        catch { Dispose(); throw; }
    }
    public void Dispose()
    {
        if (File.Exists(Path)) File.Delete(Path);
        if (Directory.Exists(directory)) Directory.Delete(directory);
    }
}
