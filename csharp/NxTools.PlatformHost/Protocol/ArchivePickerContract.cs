using System.Text.Json;
using System.Text.Json.Serialization;
namespace NxTools.PlatformHost.Protocol;
[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
internal sealed record ArchivePickerCommand {
    public required uint Version {get;init;}
    public required Guid OperationId {get;init;}
    public required Guid SessionId {get;init;}
    public required ulong Generation {get;init;}
    public required long OwnerWindowHandle {get;init;}
    public required string Purpose {get;init;}
    public string? CurrentDirectory {get;init;}
    public string? SuggestedName {get;init;}
    internal static ArchivePickerCommand Parse(ProtocolEnvelope envelope) {
        var c=ArchiveJobWire.Data(envelope,"archive_picker").Deserialize<ArchivePickerCommand>(ArchiveJobWire.Strict)??throw new InvalidDataException();
        if(c.Version!=1 || c.OperationId==Guid.Empty || c.SessionId==Guid.Empty || c.Generation==0 || c.OwnerWindowHandle==0 || envelope.CorrelationId!=c.OperationId || c.Purpose is not ("files" or "folders" or "destination" or "save") || c.CurrentDirectory is not null && !ArchiveJobWire.PathValid(c.CurrentDirectory) || c.SuggestedName is not null && (c.Purpose!="save" || !ArchiveJobWire.NameValid(c.SuggestedName)))throw new InvalidDataException();
        return c;
    }
}
internal sealed record ArchiveOwnedPickerResult(uint Version,Guid OperationId,Guid SessionId,ulong Generation,string[] Paths,bool Cancelled,string? Code=null,int? NativeErrorCode=null) {
    internal const int MaxPaths=4096;
    internal const int MaxPathBytes=262144;
    internal static bool SelectionValid(string[] paths) {
        if(paths.Length>MaxPaths || !paths.All(ArchiveJobWire.PathValid) || paths.Sum(System.Text.Encoding.UTF8.GetByteCount)>MaxPathBytes)return false;
        var probe=new ArchiveOwnedPickerResult(1,Guid.Empty,Guid.Empty,ulong.MaxValue,paths,false).Envelope();
        return JsonSerializer.SerializeToUtf8Bytes(probe,JsonDefaults.Options).Length<=ProtocolConstants.MaxFrameBytes;
    }
    internal ProtocolEnvelope Envelope()=>ProtocolEnvelope.Create("platform_event",new{@event="archive_picker",data=this},OperationId);
}
