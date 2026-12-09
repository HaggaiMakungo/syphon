using System.IO;
using System.IO.Compression;
using System.Security.Cryptography;
using System.Text;
namespace Syphon.Setup;
internal static class PackagePayload
{
 private static readonly byte[] BrotliMagic=Encoding.ASCII.GetBytes("SYPHON-PAYLOAD02");
 private static readonly byte[] Magic=Encoding.ASCII.GetBytes("SYPHON-PAYLOAD01");
#if SETUP_DIAGNOSTICS
 internal static string? TestSource;
#endif
 internal static Stream Open() {
#if SETUP_DIAGNOSTICS
  var source=TestSource ?? Environment.ProcessPath!;
#else
  var source=Environment.ProcessPath!;
#endif
  var file=new FileStream(source,FileMode.Open,FileAccess.Read,FileShare.Read);
  try {
   long end=file.Length;
   long checksumOffset=0,securityOffset=0;
   // Authenticode appends its certificate after the signed payload. Its PE directory
   // identifies that boundary, so signing does not change payload discovery.
   using(var reader=new BinaryReader(file,Encoding.UTF8,true)) {
    file.Position=0x3c;var pe=reader.ReadInt32();
    if(pe>0&&pe<file.Length-256) {file.Position=pe+24;var kind=reader.ReadUInt16();var directory=pe+24+(kind==0x20b?112:96)+32;checksumOffset=pe+24+64;securityOffset=directory;file.Position=directory;var cert=reader.ReadUInt32();var size=reader.ReadUInt32();if(cert>0&&size>0&&cert+(long)size==file.Length)end=cert;}
   }
   for(int pad=0;pad<8;pad++) {
    if(end<64+pad)break;file.Position=end-64-pad;var footer=new byte[64];file.ReadExactly(footer);
    var brotli=footer.AsSpan(0,16).SequenceEqual(BrotliMagic);
    if(!brotli&&!footer.AsSpan(0,16).SequenceEqual(Magic))continue;
    var start=BitConverter.ToInt64(footer,16);var length=BitConverter.ToInt64(footer,24);
    if(start<=0||length<=0||start!=end-64-pad-length)throw new InvalidDataException("Invalid installer payload boundary.");
    var slice=new SliceStream(file,start,length);
    var digest=SHA256.HashData(slice);if(!digest.AsSpan().SequenceEqual(footer.AsSpan(32,32)))throw new InvalidDataException("The installer payload is damaged. Download it again.");
    slice.Position=0;
    if(!brotli)return slice;
    if(checksumOffset==0||securityOffset+8>start)throw new InvalidDataException("Invalid Setup core.");
    return Expand(slice,file,start,checksumOffset,securityOffset);
   }
   throw new IOException("This copy is an uninstaller. Open the full Syphon Setup to install.");
  }catch{file.Dispose();throw;}
 }
 private static Stream Expand(Stream slice,FileStream installer,long coreLength,long checksumOffset,long securityOffset) {
  Span<byte> header=stackalloc byte[20];
  slice.ReadExactly(header);
  var size=BitConverter.ToInt64(header[..8]);
  if(size<=0||size>2_000_000_000)throw new InvalidDataException("Invalid decompressed package size.");
  var path=Path.Combine(Path.GetTempPath(),$"Syphon-payload-{Guid.NewGuid():N}.zip");
  var output=new ExpandedPayload(path,installer,coreLength,checksumOffset,securityOffset,header[8..].ToArray());
  try {
   using var input=new BrotliStream(slice,CompressionMode.Decompress,leaveOpen:true);
   var buffer=new byte[131072];long remaining=size;
   while(remaining>0) {
    var read=input.Read(buffer,0,(int)Math.Min(buffer.Length,remaining));
    if(read==0)throw new InvalidDataException("Compressed installer ended early.");
    output.Write(buffer,0,read);remaining-=read;
   }
   if(input.ReadByte()!=-1)throw new InvalidDataException("Compressed installer exceeds its declared size.");
   output.Position=0;
   return output;
  } catch {output.Dispose();throw;}
 }

 internal sealed class ExpandedPayload(string path,FileStream installer,long coreLength,long checksumOffset,long securityOffset,byte[] patch)
   : FileStream(path,FileMode.CreateNew,FileAccess.ReadWrite,FileShare.None,131072,FileOptions.DeleteOnClose) {
  internal Stream OpenCore() => new SliceStream(installer,0,coreLength,leaveOpen:true,checksumOffset,securityOffset,patch);
  protected override void Dispose(bool disposing) {if(disposing)installer.Dispose();base.Dispose(disposing);}
 }

 private sealed class SliceStream(FileStream file,long start,long length,bool leaveOpen=false,long checksumOffset=0,long securityOffset=0,byte[]? patch=null):Stream {
  private long position;
  public override bool CanRead=>true;public override bool CanWrite=>false;public override bool CanSeek=>true;public override long Length=>length;
  public override long Position{get=>position;set{if(value<0||value>length)throw new IOException("Invalid package position.");position=value;}}
  public override int Read(byte[] buffer,int offset,int count)=>Read(buffer.AsSpan(offset,count));
  public override int Read(Span<byte> buffer) {
   file.Position=start+position;
   var read=file.Read(buffer[..(int)Math.Min(buffer.Length,length-position)]);
   if(patch is not null) {
    Restore(buffer[..read],position,checksumOffset,patch.AsSpan(0,4));
    Restore(buffer[..read],position,securityOffset,patch.AsSpan(4,8));
   }
   position+=read;
   return read;
  }
  private static void Restore(Span<byte> buffer,long position,long offset,ReadOnlySpan<byte> bytes) {
   var start=Math.Max(position,offset);
   var end=Math.Min(position+buffer.Length,offset+bytes.Length);
   if(start<end)bytes.Slice((int)(start-offset),(int)(end-start)).CopyTo(buffer[(int)(start-position)..]);
  }
  public override long Seek(long offset,SeekOrigin origin){Position=origin switch{SeekOrigin.Begin=>offset,SeekOrigin.Current=>position+offset,_=>length+offset};return position;}
  public override void Flush(){}public override void SetLength(long value)=>throw new NotSupportedException();public override void Write(byte[] buffer,int offset,int count)=>throw new NotSupportedException();protected override void Dispose(bool disposing){if(disposing&&!leaveOpen)file.Dispose();base.Dispose(disposing);}
 }
}
