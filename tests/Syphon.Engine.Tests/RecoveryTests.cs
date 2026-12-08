using System.Text.Json;
using Syphon.Core;
using Syphon.Engine;
using Syphon.TestServer;

internal static class RecoveryTests
{
    public static async Task RunAsync(string root, FixtureServer server, Func<string, Func<Task>, Task> run)
    {
        static void Check(bool ok, string message) { if (!ok) throw new InvalidOperationException(message); }
        StoredDownload Task(string code) => new() { Url="https://example.test/file?credential=secret", Destination=Path.Combine(root,"file.bin"),
            PartPath=Path.Combine(root,"file.part"), State=DownloadState.Failed, FailureCode=code, Message="Cookie: session=secret", Diagnostic="raw secret" };
        await run("Recovery categories give safe actionable guidance without echoing credentials", () => {
            foreach (var (category,action,word) in new[] {
                ("network","retry","connection"), ("server","retry","connection"), ("disk-full","retry","Free space"),
                ("file-permission","retry","folder"), ("tls","retry","clock"), ("http-429","retry","Wait"),
                ("http-401","source","sign in"), ("http-403","source","fresh link"), ("http-404","source","original page"),
                ("http-410","source","original page"), ("account-required","source","sign in"), ("format-unavailable","source","qualities"),
                ("protected-media","none","DRM"), ("integrity","restart","verification"), ("unknown","retry","retry") }) {
                var info=DownloadRecovery.Describe(Task(category))!;
                Check(info.Action==action && (info.Summary+info.NextStep).Contains(word,StringComparison.OrdinalIgnoreCase),category+" has incorrect guidance");
                Check(!JsonSerializer.Serialize(info).Contains("secret",StringComparison.OrdinalIgnoreCase),"Raw credentials leaked");
            }
            Check(DownloadRecovery.Describe(Task("network") with { State=DownloadState.Completed }) is null,"Completed item has failure guidance");
            Check(DownloadRecovery.Describe(Task("unknown") with { FailureCode=null,Diagnostic="HTTP 403" })!.Action=="source","Legacy HTTP diagnosis lost");
            Check(DownloadRecovery.Describe(Task("unknown") with { FailureCode=null,Diagnostic="Tool: yt-dlp · Exit code: 1 · Category: disk-full" })!.NextStep.Contains("Free space"),"Legacy media category lost");
            Check(DownloadRecovery.Describe(Task("network") with { RestartRequired=true })!.Action=="restart","Unsafe partials offered resume");
            return System.Threading.Tasks.Task.CompletedTask;
        });
        await run("Recovery HTTP failures persist their category and refuse blind failed-item retry", async () => {
            var folder=Path.Combine(root,Guid.NewGuid().ToString("N"));
            Guid last=Guid.Empty;
            await using(var owner=await DownloadCoordinator.OpenAsync(folder)) {
                foreach(var status in new[]{401,403,404,410}) {
                    var task=owner.Add(new Uri(server.BaseAddress,"status/"+status),Path.Combine(folder,status+".bin"));
                    owner.Resume(task.Id); await owner.WaitForIdleAsync(task.Id);
                    var failed=owner.Get(task.Id); last=task.Id;
                    Check(failed.State==DownloadState.Failed && failed.FailureCode=="http-"+status,"Actual HTTP failure lost its category");
                    try { owner.RetryFailed(task.Id); throw new Exception("Blind retry was accepted"); }
                    catch(InvalidOperationException) { }
                    Check(owner.Get(task.Id).State==DownloadState.Failed,"Blocked item was mutated");
                }
                var paused=owner.Add(new Uri(server.BaseAddress,"file?size=20"),Path.Combine(folder,"paused.bin"),addPaused:true);
                Check(!owner.RetryFailed(paused.Id) && owner.Get(paused.Id).State==DownloadState.Paused,"Paused item retried");
            }
            await using var reopened=await DownloadCoordinator.OpenAsync(folder);
            Check(reopened.Get(last).FailureCode=="http-410" && DownloadRecovery.Describe(reopened.Get(last))!.Action=="source","Recovery category did not survive reopening");
        });
        await run("Recovery distinguishes rate limiting and server failures after the retry budget", async () => {
            var folder=Path.Combine(root,Guid.NewGuid().ToString("N"));
            await using var owner=await DownloadCoordinator.OpenAsync(folder,new TransferOptions { MaximumRetries=0 });
            foreach(var (status,code) in new[]{(429,"http-429"),(503,"server")}) {
                var task=owner.Add(new Uri(server.BaseAddress,"status/"+status),Path.Combine(folder,status+".bin"));
                owner.Resume(task.Id); await owner.WaitForIdleAsync(task.Id);
                Check(owner.Get(task.Id).FailureCode==code,"Rate limiting was reported as a connection failure");
            }
        });
        await run("Recovery classifies storage and media failures before exposing fixed guidance", () => {
            Check(DownloadRecovery.Category(new UnauthorizedAccessException("private folder"))=="file-permission","Folder access failure misclassified");
            Check(DownloadRecovery.Category(new IOException("private path",unchecked((int)0x80070070)))=="disk-full","Windows disk-full code lost");
            try { DownloadSafety.EnsureSpace(Path.Combine(root,"file.bin"),100,_=>0); throw new Exception("Low disk space accepted"); }
            catch(IOException error) { Check(DownloadRecovery.Category(error)=="disk-full","Low-space protection category lost"); }
            var classifier=new MediaErrorClassifier(); classifier.Observe("No space left on device https://site.test/?token=secret");
            Check(DownloadRecovery.Category(classifier.Failure("yt-dlp",1))=="disk-full","Media category lost");
            return System.Threading.Tasks.Task.CompletedTask;
        });
    }
}
