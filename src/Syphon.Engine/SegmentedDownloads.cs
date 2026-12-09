using System.Collections.Concurrent;
using System.Diagnostics;
using System.Net;
using System.Runtime.ExceptionServices;
using System.Security.Cryptography;
using Syphon.Core;

namespace Syphon.Engine;

public sealed partial class DownloadCoordinator
{
    internal static string SegmentPath(StoredDownload task, int index) => $"{task.PartPath}.{index}";
    private static void DeleteSegmentFiles(StoredDownload task)
    { foreach (var segment in task.Segments) File.Delete(SegmentPath(task, segment.Index)); }

    private void CheckSegmentStatus(HttpResponseMessage response)
    {
        var code = (int)response.StatusCode;
        if (code is 408 or 429 or 500 or 502 or 503 or 504)
        {
            var retry = response.Headers.RetryAfter;
            var delay = retry?.Delta ?? (retry?.Date - DateTimeOffset.UtcNow);
            if (delay > options.MaximumServerRetryDelay) throw new IOException("The server asked for a longer wait than automatic retries allow. Resume later.");
            throw new TransientException($"HTTP {code}", delay);
        }
        if (code >= 400 && code != 416) throw new StatusException(code);
    }

    private static void ValidateSegmentResponse(HttpResponseMessage response, StoredDownload task, long start, long end)
    {
        CheckBrowserFileResponse(response, task);
        var range = response.Content.Headers.ContentRange;
        if (response.StatusCode != HttpStatusCode.PartialContent || range is null || range.Unit != "bytes" ||
            range.From != start || range.To != end || range.Length != task.Total ||
            response.Content.Headers.ContentLength != end - start + 1 ||
            response.Headers.ETag is not { IsWeak: false } tag || tag.Tag != task.ETag ||
            response.RequestMessage?.RequestUri?.AbsoluteUri != task.EffectiveUrl ||
            response.Content.Headers.ContentEncoding.Any(e => !e.Equals("identity", StringComparison.OrdinalIgnoreCase)))
            throw new RestartException("The server changed the file or returned incompatible ranges. Restart fresh using one connection.");
    }

    private async Task<bool> PrepareSegmentsAsync(Guid id, CancellationToken token)
    {
        var task = Get(id);
        using var probe = await transport.GetResponseAsync(new(task.EffectiveUrl!), token, 0, task.ETag, 0, RequestContext(id)).ConfigureAwait(false);
        CheckSegmentStatus(probe);
        CheckBrowserFileResponse(probe, task);
        if (probe.StatusCode == HttpStatusCode.OK) return false;
        ValidateSegmentResponse(probe, task, 0, 0);
        await using var input = await probe.Content.ReadAsStreamAsync(token).ConfigureAwait(false);
        using var idle = CancellationTokenSource.CreateLinkedTokenSource(token);
        idle.CancelAfter(options.BodyIdleTimeout);
        var one = new byte[1];
        try
        {
            if (await bandwidth.ReadAsync(input, one, id, options.BodyIdleTimeout, token).ConfigureAwait(false) != 1) throw new EndOfStreamException();
            if (await bandwidth.ReadAsync(input, one, id, options.BodyIdleTimeout, token).ConfigureAwait(false) != 0)
                throw new RestartException("The server returned an oversized range. Restart required.");
        }
        catch (OperationCanceledException) when (!token.IsCancellationRequested)
        { throw new TransientException("The server stopped sending the range probe."); }
        catch (IOException ex) when (ex is not RestartException) { throw new TransientException("The range probe ended unexpectedly."); }
        var length = task.Total!.Value;
        var count = options.MaximumConnectionsPerFile;
        var segments = Enumerable.Range(0, count).Select(index =>
        {
            // Division before multiplication keeps offsets valid for 64-bit representations.
            var start = length / count * index + Math.Min(index, length % count);
            var size = length / count + (index < length % count ? 1 : 0);
            return new DownloadSegment(index, start, size, 0, []);
        }).ToArray();
        Update(id, t => t with { Segments = segments, Blocks = [], Committed = 0, Received = 0 });
        Boundary?.Invoke("SegmentsPlanned", Get(id));
        return true;
    }

    private async Task TransferSegmentsAsync(Guid id, Worker worker, CancellationToken token)
    {
        var task = Get(id);
        using var siblings = CancellationTokenSource.CreateLinkedTokenSource(token);
        var live = new ConcurrentDictionary<int, long>(task.Segments.Select(s => new KeyValuePair<int, long>(s.Index, s.Committed)));
        var startedAt = task.Committed;
        var clock = Stopwatch.StartNew();
        var errors = new object();
        Exception? failure = null;
        int connections = 0;
        var maximum = Math.Min(worker.RangeConnectionLimit, Math.Max(1, options.MaximumConnectionsPerFile >> Math.Min(task.RetryCount, 3)));
        var adaptive = options.AdaptiveConnectionsEnabled;
        var permitted = adaptive ? Math.Min(2, maximum) : maximum;
        using var perFile = new SemaphoreSlim(permitted, maximum);
        var admission = new object();
        var productive = new ConcurrentDictionary<int, bool>();
        var firstProgress = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var deferUntil = TimeSpan.Zero;
        Task? capacityRecheck = null;
        var recheckedCapacity = false;

        var segmentLimits = new ConcurrentDictionary<int, long>(task.Segments.Select(s => new KeyValuePair<int, long>(s.Index, s.Length)));
        var stealGate = new object();
        var nextSegmentIndex = task.Segments.Max(s => s.Index) + 1;
        const long MinimumStealRemaining = 4L * 1024 * 1024;
        const int MaxTotalSegments = 64;

        void GrowAfterProgress(int index)
        {
            productive[index] = true;
            lock (admission)
            {
                if (worker.RangeConnectionLimit != int.MaxValue || permitted >= maximum ||
                    productive.Values.Count(hasSample => hasSample) < permitted)
                    return;
                permitted++;
                perFile.Release();
            }
        }

        async Task WaitForServerAsync()
        {
            while (true)
            {
                TimeSpan remaining;
                lock (admission) remaining = deferUntil - clock.Elapsed;
                if (remaining <= TimeSpan.Zero) return;
                await Task.Delay(remaining, siblings.Token).ConfigureAwait(false);
            }
        }

        async Task RecheckCapacityAsync()
        {
            try
            {
                await WaitForServerAsync().ConfigureAwait(false);
                lock (admission)
                {
                    if (siblings.IsCancellationRequested || productive.IsEmpty) return;
                    // Try one spare slot while an existing range is still making progress.
                    recheckedCapacity = true;
                    worker.RangeConnectionLimit = ++permitted;
                    perFile.Release();
                }
            }
            catch (OperationCanceledException) when (siblings.IsCancellationRequested) { }
        }

        async Task<bool> TryDeferRefusedRangeAsync(TransientException refusal)
        {
            // A refusal can arrive before the first accepted body. Give that body a bounded chance
            // to establish progress. A server-wide failure still follows the normal retry path.
            if (!firstProgress.Task.IsCompleted)
            {
                try { await firstProgress.Task.WaitAsync(TimeSpan.FromMilliseconds(250), siblings.Token).ConfigureAwait(false); }
                catch (TimeoutException) { return false; }
            }
            lock (admission)
            {
                if (permitted <= 1 || (productive.IsEmpty && !recheckedCapacity)) return false;
                // The initial full response can briefly occupy a server slot. Recheck only
                // the first refusal with two permits, and keep the lower limit if refused again.
                var shouldRecheck = permitted == 2 && worker.RangeConnectionLimit == int.MaxValue;
                worker.RangeConnectionLimit = --permitted;
                var due = clock.Elapsed + RetryDelay(1, refusal.RetryAfter);
                if (due > deferUntil) deferUntil = due;
                if (shouldRecheck) capacityRecheck = RecheckCapacityAsync();
                return true;
            }
        }

        Update(id, t => t with { State = DownloadState.Downloading, Message = $"Downloading with up to {task.Segments.Length} connections…", Connections = 0 });

        async Task DownloadPart(DownloadSegment segment)
        {
            while (true)
            {
                long targetLength;
                lock (stealGate) targetLength = segmentLimits[segment.Index];
                if (segment.Committed >= targetLength) return;
                var (complete, retryNumber) = await DownloadPartOnce(segment).ConfigureAwait(false);
                if (complete) return;
                siblings.Token.ThrowIfCancellationRequested();
                if (retryNumber == 0) continue;
                var checkpoint = Get(id);
                segment = checkpoint.Segments.First(s => s.Index == segment.Index);
                Boundary?.Invoke("RangeRetryWaiting", checkpoint);
                await Task.Delay(RetryDelay(retryNumber, null), siblings.Token).ConfigureAwait(false);
            }
        }

        DownloadSegment? TryStealSegment()
        {
            lock (stealGate)
            {
                if (siblings.IsCancellationRequested || nextSegmentIndex >= MaxTotalSegments) return null;
                int bestIndex = -1;
                long bestRemaining = 0;
                foreach (var kv in segmentLimits)
                {
                    var currentCommitted = live.GetValueOrDefault(kv.Key, 0);
                    var remaining = kv.Value - currentCommitted;
                    if (remaining > bestRemaining)
                    {
                        bestRemaining = remaining;
                        bestIndex = kv.Key;
                    }
                }
                if (bestIndex < 0 || bestRemaining < MinimumStealRemaining) return null;
                var currentLimit = segmentLimits[bestIndex];
                var currentPos = live.GetValueOrDefault(bestIndex, 0);
                // Align split to 64 KiB boundary so disk writes remain block-aligned.
                var splitOffset = (currentPos + bestRemaining / 2 + 65535L) & ~65535L;
                if (splitOffset <= currentPos || splitOffset >= currentLimit) return null;

                var newIndex = nextSegmentIndex++;
                segmentLimits[bestIndex] = splitOffset;
                var stolenLength = currentLimit - splitOffset;
                segmentLimits[newIndex] = stolenLength;
                live[newIndex] = 0;

                DownloadSegment? created = null;
                Update(id, t =>
                {
                    var victim = t.Segments.First(s => s.Index == bestIndex);
                    created = new DownloadSegment(newIndex, victim.Start + splitOffset, victim.Length - splitOffset, 0, []);
                    var updated = t.Segments.Select(s => s.Index == bestIndex ? s with { Length = splitOffset } : s)
                        .Append(created).ToArray();
                    return t with { Segments = updated };
                });
                return created;
            }
        }

        async Task RunWorkerWithStealing(DownloadSegment initial)
        {
            var current = initial;
            while (current is not null)
            {
                await DownloadPart(current).ConfigureAwait(false);
                current = TryStealSegment();
            }
        }

        int ReserveRangeRetry(int index)
        {
            if (siblings.IsCancellationRequested || !productive.Keys.Any(other => other != index)) return 0;
            lock (admission)
            {
                var used = task.RetryCount + worker.RetriedRanges.Count;
                return used < options.MaximumRetries && worker.RetriedRanges.Add(index) ? used + 1 : 0;
            }
        }

        async Task<(bool Complete, int RetryNumber)> DownloadPartOnce(DownloadSegment segment)
        {
            var retryNumber = 0;
            var admitted = false;
            try
            {
                await perFile.WaitAsync(siblings.Token).ConfigureAwait(false);
                admitted = true;
                if (adaptive) await WaitForServerAsync().ConfigureAwait(false);
                long targetLength;
                lock (stealGate) targetLength = segmentLimits[segment.Index];
                if (segment.Committed >= targetLength) return (true, 0);
                var start = segment.Start + segment.Committed;
                var end = segment.Start + targetLength - 1;
                using var response = await transport.GetResponseAsync(new(task.EffectiveUrl!), siblings.Token, start, task.ETag, end, RequestContext(id)).ConfigureAwait(false);
                try { CheckSegmentStatus(response); }
                catch (TransientException ex) when (adaptive && response.StatusCode == HttpStatusCode.ServiceUnavailable)
                {
                    if (!await TryDeferRefusedRangeAsync(ex).ConfigureAwait(false)) throw;
                    // The rejected permit is retired. The range can retry using a healthy slot.
                    admitted = false;
                    return (false, 0);
                }
                ValidateSegmentResponse(response, task, start, end);
                Interlocked.Increment(ref connections);
                Update(id, t => t with { Connections = Volatile.Read(ref connections) }, false);
                try
                {
                    await using var file = new FileStream(SegmentPath(task, segment.Index), FileMode.OpenOrCreate,
                        FileAccess.ReadWrite, FileShare.None, 65536, FileOptions.Asynchronous | FileOptions.SequentialScan);
                    if (file.Length != segment.Committed) throw new RestartException("A download part changed. Restart required.");
                    file.Position = segment.Committed;
                    var blocks = segment.Blocks.ToList();
                    using var blockHash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
                    long received = segment.Committed;
                    long blockStart = received;
                    int blockLength = 0;
                    var lastCheckpoint = clock.Elapsed;
                    var lastProgress = clock.Elapsed;

                    void Checkpoint()
                    {
                        Boundary?.Invoke("SegmentBeforeFlush", Get(id));
                        file.Flush(true);
                        Boundary?.Invoke("SegmentAfterFlush", Get(id));
                        if (blockLength > 0)
                        {
                            blocks.Add(new(blockStart, blockLength, Convert.ToHexStringLower(blockHash.GetHashAndReset())));
                            blockStart = received; blockLength = 0;
                        }
                        Update(id, t =>
                        {
                            // Read length under the same coordinator gate as the write. A stealing
                            // worker may have shortened this range since the last checkpoint.
                            var current = t.Segments.First(s => s.Index == segment.Index);
                            var committed = segment with { Length = current.Length, Committed = received, Blocks = blocks.ToArray() };
                            var updated = t.Segments.Select(s => s.Index == segment.Index ? committed : s).ToArray();
                            return t with { Segments = updated, Committed = updated.Sum(s => s.Committed) };
                        });
                        Boundary?.Invoke("SegmentAfterCommit", Get(id));
                        lastCheckpoint = clock.Elapsed;
                    }

                    try
                    {
                        await using var input = await response.Content.ReadAsStreamAsync(siblings.Token).ConfigureAwait(false);
                        using var idle = CancellationTokenSource.CreateLinkedTokenSource(siblings.Token);
                        var buffer = new byte[65536];
                        while (true)
                        {
                            int count;
                            try { count = await bandwidth.ReadAsync(input, buffer, id, options.BodyIdleTimeout, siblings.Token).ConfigureAwait(false); }
                            catch (OperationCanceledException) when (!siblings.IsCancellationRequested)
                            { throw new TransientException("A download connection stopped sending data."); }
                            catch (IOException) { throw new TransientException("A download connection ended unexpectedly."); }
                            finally { idle.CancelAfter(Timeout.InfiniteTimeSpan); }
                            if (count == 0) break;
                            bool stoppedAtStolenLimit = false;
                            int allowed;
                            lock (stealGate)
                            {
                                var currentLimit = segmentLimits[segment.Index];
                                if (received + count > currentLimit)
                                {
                                    allowed = (int)Math.Max(0, currentLimit - received);
                                    stoppedAtStolenLimit = true;
                                }
                                else allowed = count;
                                if (allowed > 0) live[segment.Index] = received + allowed;
                            }
                            if (allowed > 0)
                            {
                                await file.WriteAsync(buffer.AsMemory(0, allowed), CancellationToken.None).ConfigureAwait(false);
                                blockHash.AppendData(buffer, 0, allowed);
                            }
                            var previous = received - segment.Committed;
                            received += allowed; blockLength += allowed;
                            if (previous == 0 && allowed > 0)
                            {
                                productive[segment.Index] = false;
                                if (adaptive) firstProgress.TrySetResult();
                            }
                            if (adaptive && previous < 256 * 1024 && received - segment.Committed >= 256 * 1024)
                                GrowAfterProgress(segment.Index);
                            if (blockLength >= 1048576 || clock.Elapsed - lastCheckpoint >= TimeSpan.FromSeconds(2)) Checkpoint();
                            if (clock.Elapsed - lastProgress >= TimeSpan.FromMilliseconds(100))
                            {
                                var bytes = live.Values.Sum();
                                Update(id, t => t with { Received = bytes, Connections = Volatile.Read(ref connections),
                                    BytesPerSecond = (bytes - startedAt) / Math.Max(.001, clock.Elapsed.TotalSeconds) }, false);
                                lastProgress = clock.Elapsed;
                            }
                            if (stoppedAtStolenLimit) break;
                            siblings.Token.ThrowIfCancellationRequested();
                        }
                        long finalLimit;
                        lock (stealGate) finalLimit = segmentLimits[segment.Index];
                        if (received != finalLimit) throw new TransientException("A range ended before all its bytes arrived.");
                    }
                    catch (TransientException)
                    {
                        retryNumber = ReserveRangeRetry(segment.Index);
                        if (retryNumber == 0) throw;
                    }
                    finally { Checkpoint(); }
                }
                finally
                {
                    productive.TryRemove(segment.Index, out _);
                    Interlocked.Decrement(ref connections);
                }
                return (retryNumber == 0, retryNumber);
            }
            catch (Exception ex)
            {
                if (ex is not OperationCanceledException)
                    lock (errors) { if (failure is null || ex is RestartException) failure = ex; }
                siblings.Cancel();
                throw;
            }
            finally { if (admitted) perFile.Release(); }
        }

        try { await Task.WhenAll(task.Segments.Select(RunWorkerWithStealing)).ConfigureAwait(false); }
        catch
        {
            if (failure is not null)
            {
                var remaining = deferUntil - clock.Elapsed;
                if (IsTransient(failure) && remaining > ((failure as TransientException)?.RetryAfter ?? TimeSpan.Zero))
                    throw new TransientException(failure.Message, remaining);
                ExceptionDispatchInfo.Capture(failure).Throw();
            }
            throw;
        }
        finally
        {
            if (capacityRecheck is not null)
            {
                siblings.Cancel();
                await capacityRecheck.ConfigureAwait(false);
            }
        }
        token.ThrowIfCancellationRequested();
        Update(id, t => t with { Received = t.Committed, Connections = 0 });
    }

    private async Task AssembleSegmentsAsync(Guid id, CancellationToken token)
    {
        var task = Get(id);
        ValidateCoverage(task);
        if (options.DiskSpaceProtectionEnabled) DownloadSafety.EnsureSpace(task.PartPath, task.Total!.Value);
        if (task.Segments.Any(s => s.Committed != s.Length)) throw new RestartException("Download coverage is incomplete. Restart required.");
        Update(id, t => t with { State = DownloadState.Assembling, Connections = 0, Message = "Verifying and joining download parts…" });
        Boundary?.Invoke("BeforeAssembly", Get(id));
        using var hash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
        await using (var output = new FileStream(task.PartPath, FileMode.Create, FileAccess.Write, FileShare.None, 65536, true))
        {
            var buffer = new byte[65536];
            foreach (var segment in task.Segments.OrderBy(s => s.Start))
            {
                var path = SegmentPath(task, segment.Index);
                if (!File.Exists(path)) throw new RestartException("A committed download part is missing. Restart required.");
                await using var input = new FileStream(path, FileMode.Open, FileAccess.ReadWrite, FileShare.None, 65536, true);
                if (input.Length < segment.Committed) throw new RestartException("A download part is shorter than its checkpoint. Restart required.");
                long position = 0;
                foreach (var block in segment.Blocks)
                {
                    if (!IsValidCheckpointBlock(block, position, segment.Committed))
                        throw new RestartException("A part checkpoint is invalid. Restart required.");
                    using var blockHash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
                    var remaining = block.Length;
                    while (remaining > 0)
                    {
                        var count = await input.ReadAsync(buffer.AsMemory(0, Math.Min(buffer.Length, remaining)), token).ConfigureAwait(false);
                        if (count == 0) throw new RestartException("A part is incomplete. Restart required.");
                        await output.WriteAsync(buffer.AsMemory(0, count), token).ConfigureAwait(false);
                        hash.AppendData(buffer, 0, count); blockHash.AppendData(buffer, 0, count); remaining -= count;
                        Boundary?.Invoke("DuringAssembly", Get(id));
                    }
                    if (Convert.ToHexStringLower(blockHash.GetHashAndReset()) != block.Sha256)
                        throw new RestartException("A part changed during assembly. Restart required.");
                    position += block.Length;
                }
                if (position != segment.Committed)
                    throw new RestartException("A part checkpoint has missing coverage. Restart required.");
                if (input.Length > position) { input.SetLength(position); input.Flush(true); }
            }
            await output.FlushAsync(token).ConfigureAwait(false); output.Flush(true);
        }
        Boundary?.Invoke("AssemblyFlushed", Get(id));
        var digest = Convert.ToHexStringLower(hash.GetHashAndReset());
        Update(id, t => t with { Sha256 = digest, Received = t.Committed });
    }

    private static void ValidateCoverage(StoredDownload task)
    {
        if (task.Total is null || task.ETag is null || task.EffectiveUrl is null || task.Segments.Length is < 2 or > 64)
            throw new InvalidDataException("The download range manifest is invalid. Restart required.");
        long end = 0;
        var seenIndices = new HashSet<int>();
        foreach (var part in task.Segments.OrderBy(s => s.Start))
        {
            if (part.Index < 0 || !seenIndices.Add(part.Index) || part.Start != end || part.Length <= 0 || part.Length > task.Total - end ||
                part.Committed < 0 || part.Committed > part.Length)
                throw new InvalidDataException("Download ranges overlap or have gaps. Restart required.");
            end += part.Length;
        }
        if (end != task.Total || task.Segments.Sum(s => s.Committed) != task.Committed)
            throw new InvalidDataException("Download coverage is inconsistent. Restart required.");
    }

    private static bool IsValidCheckpointBlock(CheckpointBlock block, long position, long committed) =>
        block.Offset == position && block.Length is > 0 and <= 2097152 && block.Length <= committed - position;

    private static async Task<StoredDownload> RecoverSegmentsAsync(StoredDownload task)
    {
        try
        {
            ValidateCoverage(task);
            foreach (var segment in task.Segments.OrderBy(s => s.Start))
            {
                var path = SegmentPath(task, segment.Index);
                if (!File.Exists(path))
                {
                    if (segment.Committed != 0) throw new InvalidDataException("A committed download part is missing. Restart required.");
                    continue;
                }
                await using var file = new FileStream(path, FileMode.Open, FileAccess.ReadWrite, FileShare.None, 65536, true);
                if (file.Length < segment.Committed) throw new InvalidDataException("A download part is shorter than its checkpoint. Restart required.");
                long position = 0;
                var buffer = new byte[65536];
                foreach (var block in segment.Blocks)
                {
                    if (!IsValidCheckpointBlock(block, position, segment.Committed))
                        throw new InvalidDataException("A part checkpoint is invalid. Restart required.");
                    using var hash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
                    var remaining = block.Length;
                    while (remaining > 0)
                    {
                        var count = await file.ReadAsync(buffer.AsMemory(0, Math.Min(buffer.Length, remaining))).ConfigureAwait(false);
                        if (count == 0) throw new InvalidDataException("A download part is incomplete. Restart required.");
                        hash.AppendData(buffer, 0, count); remaining -= count;
                    }
                    if (Convert.ToHexStringLower(hash.GetHashAndReset()) != block.Sha256)
                        throw new InvalidDataException("A download part was modified. Restart required.");
                    position += block.Length;
                }
                if (position != segment.Committed) throw new InvalidDataException("A part checkpoint has missing coverage. Restart required.");
                if (file.Length != position) { file.SetLength(position); file.Flush(true); }
            }
            // A crashed assembly is disposable: committed segment files remain the source of truth.
            if (task.Sha256 is not null && !await MatchesAsync(task.PartPath, task.Total!.Value, task.Sha256).ConfigureAwait(false))
                task = task with { Sha256 = null };
            return task with { State = task.State is DownloadState.Failed or DownloadState.Cancelled ? task.State : DownloadState.Paused,
                Connections = 0, Received = task.Committed, BytesPerSecond = 0, RetryAt = null,
                Message = task.RestartRequired ? task.Message : "Download parts verified. Resume when ready." };
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or InvalidDataException)
        { return task with { State = DownloadState.Failed, RestartRequired = true, Connections = 0, Message = ex.Message }; }
    }
}
