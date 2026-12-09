using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.IO;

namespace Syphon.Setup;

internal static class LegacyShutdown
{
    internal static void Request(string root, IEnumerable<int> processIds)
    {
        var binaries = new[] { Path.Combine(root, "app", "qml.exe"), Path.Combine(root, "app", "Syphon.exe") };
        var qt = File.Exists(binaries[0]);
        var image = qt ? binaries[0] : binaries[1];
        var applications = new List<ApplicationIdentity>();
        foreach (var id in processIds)
        {
            try
            {
                using var process = Process.GetProcessById(id);
                var start = process.StartTime.ToFileTimeUtc();
                if (string.Equals(process.MainModule?.FileName, image, StringComparison.OrdinalIgnoreCase))
                    applications.Add(new ApplicationIdentity(id, new() { dwLowDateTime = (int)start, dwHighDateTime = (int)(start >> 32) }));
            }
            catch (Exception ex) when (ex is ArgumentException or InvalidOperationException or Win32Exception) { }
        }
        if (applications.Count == 0)
            return;

        var result = RmStartSession(out var session, 0, new StringBuilder(33));
        if (result != 0)
            throw new Win32Exception(result);
        try
        {
            result = RmRegisterResources(session, 0, IntPtr.Zero, (uint)applications.Count, applications.ToArray(), 0, IntPtr.Zero);
            if (result == 0)
                result = RmShutdown(session, 0, IntPtr.Zero);
            if (result != 0)
                throw new IOException("Windows could not close Syphon. Choose Quit Syphon from its system tray, then retry.", new Win32Exception(result));
        }
        finally { RmEndSession(session); }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct ApplicationIdentity(int id, System.Runtime.InteropServices.ComTypes.FILETIME start)
    {
        public int Id = id;
        public System.Runtime.InteropServices.ComTypes.FILETIME Start = start;
    }

    [DllImport("rstrtmgr.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern int RmStartSession(out uint session, int flags, StringBuilder key);
    [DllImport("rstrtmgr.dll")]
    private static extern int RmRegisterResources(uint session, uint fileCount, IntPtr files, uint appCount, [In] ApplicationIdentity[] applications, uint serviceCount, IntPtr services);
    [DllImport("rstrtmgr.dll")]
    private static extern int RmShutdown(uint session, uint flags, IntPtr callback);
    [DllImport("rstrtmgr.dll")]
    private static extern int RmEndSession(uint session);
}
