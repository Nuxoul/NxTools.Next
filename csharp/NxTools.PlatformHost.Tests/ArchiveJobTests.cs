using System.IO.Compression;
using System.Text.Json;
using NxTools.PlatformHost.Protocol;
using NxTools.PlatformHost.Windows;
using NxTools.PlatformHost.Windows.Archive;
namespace NxTools.PlatformHost.Tests;

// Effects: GUID-owned tiny sources/outputs/helper copy, original Windows Job/stdio/transactions.
// No Shell, recycle, settings, GUI, registry, service or user-owned path.
internal static class ArchiveJobTests {
    private static void Check(bool value,string detail){if(!value)throw new InvalidOperationException(detail);}
    private static string Package(){var root=Path.Combine(Path.GetTempPath(),"archive-product-"+Guid.NewGuid());Directory.CreateDirectory(root);var worker=Environment.GetEnvironmentVariable("NXTOOLS_ARCHIVE_WORKER_FIXTURE")??Path.GetFullPath(Path.Combine(AppContext.BaseDirectory,"../../../../../target/debug/nxtools-archive-worker.exe"));Check(Path.IsPathFullyQualified(worker)&&File.Exists(worker),"parent-built worker required");File.Copy(worker,Path.Combine(root,ArchiveReadHelper.DeploymentName));return root;}
    private static ProtocolEnvelope Wire(ArchiveJobCommand c)=>ProtocolEnvelope.Create("platform_command",new{command="archive_job",data=c},c.OperationId);
    private static ArchiveJobCommand Start(ArchiveJobRequest request)=>new(){Version=1,OperationId=Guid.NewGuid(),SessionId=Guid.NewGuid(),Generation=1,Action="start",Request=request};
    private static ArchiveJobCommand Control(ArchiveJobCommand original,string action,ArchiveJobReply? reply=null)=>original with{Action=action,Request=null,Reply=reply};
    private static async Task<ArchiveJobEvent> Next(ArchiveJobSession session)=>(await session.Events.ReadAsync().AsTask().WaitAsync(TimeSpan.FromSeconds(20))).Payload.GetProperty("data").Deserialize<ArchiveJobEvent>(JsonDefaults.Options)!;
    private static async Task<ArchiveJobTerminal> Finish(ArchiveJobSession session){while(true){var e=await Next(session);if(e.Terminal is {} terminal)return terminal;}}
    private static void ExportDirectoryTerminal(string name, ArchiveJobTerminal terminal) {
        var directory=Environment.GetEnvironmentVariable("NXTOOLS_ARCHIVE_DIRECTORY_TERMINALS");
        if(string.IsNullOrEmpty(directory))return;
        Check(Path.IsPathFullyQualified(directory)&&Directory.Exists(directory),"explicit existing fixture evidence directory required");
        File.WriteAllText(Path.Combine(directory,name+".json"),JsonSerializer.Serialize(terminal,JsonDefaults.Options));
    }
    private static ArchiveJobRequest Extract(string source,string destination,string policy="skip")=>new(){Kind="extract",Paths=[source],Destination=destination,Extract=new(){Strategy="smart",SingleFileFolder=false,Conflict=policy,CopyMotw=false}};
    public static Task StrictWireAndPickerCancellation(){
        var command=Start(new(){Kind="test",Paths=["C:\\owned\\tiny.zip"]});Check(ArchiveJobWire.Parse(Wire(command)).Request!.Kind=="test","roundtrip");
        var value=JsonSerializer.SerializeToNode(Wire(command),JsonDefaults.Options)!;value["payload"]!["data"]!["request"]!["delete_source"]=true;
        try{ArchiveJobWire.Parse(value.Deserialize<ProtocolEnvelope>(JsonDefaults.Options)!);throw new InvalidOperationException("unknown authority accepted");}catch(JsonException){}
        var create=Start(new(){Kind="create",Paths=["C:\\owned\\input"],Destination="C:\\owned\\out",Create=new(){Format="tar",Level="normal",StripSingleRoot=false,ExcludePatterns=[],TestAfterCreate=false,Name="out.tar"}});
        try{ArchiveJobWire.Parse(Wire(create));throw new InvalidOperationException("hidden level accepted");}catch(InvalidDataException){}
        var secret=new ArchiveJobCreate{Format="zip",Level="normal",Method="deflate",Password=[97,98,99],StripSingleRoot=false,ExcludePatterns=[],TestAfterCreate=false,Name="out.zip"};
        var serialized=JsonSerializer.SerializeToElement(secret,JsonDefaults.Options);Check(serialized.GetProperty("password").ValueKind==JsonValueKind.Array && !secret.ToString().Contains("abc"),"private array/redaction");
        var oldPrompt=new ArchiveJobPrompt(new(Guid.NewGuid(),Guid.NewGuid(),1),"conflict");
        Check(!JsonSerializer.SerializeToElement(oldPrompt,JsonDefaults.Options).TryGetProperty("display",out _),"legacy display omission");
        Check(JsonSerializer.Deserialize<ArchiveJobPrompt>(JsonSerializer.Serialize(oldPrompt,JsonDefaults.Options),ArchiveJobWire.Strict)!.Display is null,"legacy missing display");
        var display=new ArchiveJobPromptDisplay("private-member-sentinel/同名.txt",@"C:\owned\private-target-sentinel\同名.txt");
        Check(display.Valid("conflict") && !(oldPrompt with{Display=display}).ToString().Contains("sentinel"),"typed display redaction");
        Check(!new ArchiveJobPromptDisplay(null,"x").Valid("conflict") && !new ArchiveJobPromptDisplay("x","line\nbreak").Valid("conflict"),"invalid display bounds/shape");
        try{JsonSerializer.Deserialize<ArchiveJobPromptDisplay>("{\"incoming_member\":\"x\",\"target\":\"y\",\"authority\":true}",ArchiveJobWire.Strict);throw new InvalidOperationException("unknown display authority accepted");}catch(JsonException){}
        var oldTerminal=new ArchiveJobTerminal("succeeded",Journal:[]);
        Check(!JsonSerializer.SerializeToElement(oldTerminal,JsonDefaults.Options).TryGetProperty("journal_summary",out _),"legacy terminal omits summary");
        var outcomes=new ArchiveJobCommitOutcome[] {
            new("Committed",true,"retained",1,3),
            new("FailedBeforeCommit",false,"partial_removed",1,0),
            new("CommitOutcomeUnknown",null,"retained_uncertain",1,0)
        };
        var detail=new ArchiveJobCommit(2,"CommitOutcomeUnknown",false,0,Published:null,Cleanup:"retained_uncertain");
        var terminal=new ArchiveJobTerminal("cancelled",FilesCommitted:1,BytesCommitted:3,Journal:[detail],
            JournalSummary:new(3,false,outcomes));
        var frame=new ArchiveJobEvent(1,Guid.NewGuid(),Guid.NewGuid(),1,"terminal",Terminal:terminal).Envelope();
        var encoded=JsonSerializer.SerializeToUtf8Bytes(frame,JsonDefaults.Options);
        Check(encoded.Length<ProtocolConstants.MaxFrameBytes,"partial terminal fits ordinary 1MiB frame");
        var decoded=frame.Payload.GetProperty("data").Deserialize<ArchiveJobEvent>(ArchiveJobWire.Strict)!;
        Check(decoded.Terminal?.JournalSummary?.TotalRecords==3 && decoded.Terminal.JournalSummary.Outcomes[2].Published is null &&
            decoded.Terminal.Journal is { Count:1 } && !decoded.Terminal.JournalSummary.DetailComplete,"unknown/failed/committed partial summary roundtrip");
        var oldDecoded=JsonSerializer.Deserialize<ArchiveJobTerminal>(JsonSerializer.Serialize(oldTerminal,JsonDefaults.Options),ArchiveJobWire.Strict)!;
        var malformed=terminal with{JournalSummary=terminal.JournalSummary! with{TotalRecords=2}};
        Check(JsonSerializer.SerializeToElement(malformed,JsonDefaults.Options).GetProperty("journal_summary").GetProperty("total_records").GetUInt64()==2,
            "malformed native totals remain visible to Rust wire validation");
        var maxDetail=Enumerable.Range(0,256).Select(i=>new ArchiveJobCommit((ulong)i,"Committed",false,1,
            NativeIdentity:"v1:"+new string('a',60),Published:true,Cleanup:"retained")).ToArray();
        var bounded=new ArchiveJobEvent(1,Guid.NewGuid(),Guid.NewGuid(),1,"terminal",Terminal:
            new ArchiveJobTerminal("succeeded",FilesCommitted:256,BytesCommitted:256,Journal:maxDetail,
                JournalSummary:new(256,true,[new("Committed",true,"retained",256,256)]))).Envelope();
        Check(JsonSerializer.SerializeToUtf8Bytes(bounded,JsonDefaults.Options).Length<ProtocolConstants.MaxFrameBytes,
            "maximum bounded detail fits the original frame");
        Check(oldDecoded.JournalSummary is null,"old terminal decodes without summary");
        var oldAck=ProtocolEnvelope.Create("hello_ack",new{accepted_capabilities=Array.Empty<string>()});
        var newAck=ProtocolEnvelope.Create("hello_ack",new{accepted_capabilities=new[]{PlatformCapabilities.ArchiveJobLargeCount}});
        Check(!PlatformPipeClient.AcceptsArchiveJobLargeCount(oldAck) && PlatformPipeClient.AcceptsArchiveJobLargeCount(newAck),"large-count capability requires HelloAck");
        var selected=new ArchiveJobSelection(new ArchiveBrowserContext(Guid.NewGuid(),"Zip","",new ArchiveBrowserSource("v1:fixture",new uint[32],1,1)),Enumerable.Range(0,4097).Select(i=>(ulong)i).ToArray());
        var legacy=JsonSerializer.SerializeToElement(selected,JsonDefaults.Options);
        Check(!legacy.TryGetProperty("strip_prefix",out _) && JsonSerializer.Deserialize<ArchiveJobSelection>(legacy,ArchiveJobWire.Strict)!.StripPrefix is null,"selected legacy omission/default");
        var selectionExtract=new ArchiveJobExtract{Strategy="here",Conflict="skip",SingleFileFolder=false,CopyMotw=false,Selection=selected with{StripPrefix="folder/"}};
        Check(selectionExtract.Valid,"large selected prefix accepted");
        Check((selectionExtract with{Selection=selected with{StripPrefix=new string('界',86)+"/"}}).Valid,"selected prefix follows native UTF16 component budget");
        var largeCommand=Start(new(){Kind="extract",Paths=["C:\\owned\\tiny.zip"],Destination="C:\\owned\\out",Extract=selectionExtract});
        Check(ArchiveJobWire.Parse(Wire(largeCommand)).Request!.Extract!.Selection!.Ordinals.Length==4097,"large selection survives strict wire parsing");
        foreach(var invalid in new[]{"","folder","/folder/","folder\\","../","folder/../","CON/"})
            Check(!(selectionExtract with{Selection=selected with{StripPrefix=invalid}}).Valid,"invalid selected prefix "+invalid);
        Check(!(selectionExtract with{Strategy="name"}).Valid && !(selectionExtract with{Selection=selected with{Ordinals=[0,0]}}).Valid,"selected strategy/uniqueness");
        var picker=new ArchivePickerCommand{Version=1,OperationId=Guid.NewGuid(),SessionId=Guid.NewGuid(),Generation=7,OwnerWindowHandle=1,Purpose="files"};
        using var cancelled=new CancellationTokenSource();cancelled.Cancel();var result=ArchiveJobPicker.Pick(picker,0,cancelled.Token);Check(result.Cancelled && result.Paths.Length==0 && result.Generation==7,"pre-cancel must not create dialog");
        return Task.CompletedTask;
    }
    public static async Task ActualCreateExtractTestJournal(){
        var root=Package();try{
            var source=Path.Combine(root,"source.txt");File.WriteAllText(source,"tiny-private-payload");var output=Path.Combine(root,"out");Directory.CreateDirectory(output);
            await using var session=ArchiveJobSession.ForOwnedTestPackage(root);
            var create=Start(new(){Kind="create",Paths=[source],Destination=output,Create=new(){Format="zip",Level="normal",Method="deflate",StripSingleRoot=false,ExcludePatterns=[],TestAfterCreate=true,Name="created.zip"}});
            Check(session.Dispatch(Wire(create)).Success,"native create admission");var made=await Finish(session);Check(made.Outcome=="succeeded" && made.CleanupComplete && made.FilesCommitted==1 && made.BytesCommitted>0 && made.Journal is {Count:1} && made.Journal[0].State=="Committed","native create terminal "+made.Code);
            var archive=Path.Combine(output,"created.zip");using(var zip=ZipFile.OpenRead(archive)){Check(zip.Entries.Count==1,"independent entry count");using var reader=new StreamReader(zip.Entries[0].Open());Check(reader.ReadToEnd()=="tiny-private-payload","independent created bytes");}
            var test=Start(new(){Kind="test",Paths=[archive]});Check(session.Dispatch(Wire(test)).Success,"test admission");var tested=await Finish(session);Check(tested.Outcome=="succeeded" && tested.FilesVerified==1 && tested.BytesVerified==20 && tested.FilesCommitted==0 && tested.CleanupComplete,"real test counts "+tested.Code);
            var extracted=Path.Combine(root,"extracted");Directory.CreateDirectory(extracted);var extract=Start(Extract(archive,extracted));Check(session.Dispatch(Wire(extract)).Success,"extract admission");var done=await Finish(session);Check(done.Outcome=="succeeded" && done.FilesCommitted==1 && done.BytesCommitted==20 && done.Journal is {Count:1} && done.CleanupComplete,"real extract "+done.Code);Check(File.ReadAllText(Path.Combine(extracted,"source.txt"))=="tiny-private-payload","exact extracted bytes");
            Check(!session.Dispatch(Wire(extract)).Success && !session.Events.TryRead(out _),"once-only terminal duplicate");
            using var lease=File.Open(archive,FileMode.Open,FileAccess.ReadWrite,FileShare.None);File.Delete(Path.Combine(root,ArchiveReadHelper.DeploymentName));
        }finally{Directory.Delete(root,true);}
    }
    public static async Task ActualConflictGlobalAdmissionCancel(){
        var root=Package();try{
            var archive=Path.Combine(root,"tiny.zip");using(var zip=ZipFile.Open(archive,ZipArchiveMode.Create)){var entry=zip.CreateEntry("a.txt");using var writer=new StreamWriter(entry.Open());writer.Write("incoming");}
            var a=Path.Combine(root,"a");var b=Path.Combine(root,"b");Directory.CreateDirectory(a);Directory.CreateDirectory(b);File.WriteAllText(Path.Combine(a,"a.txt"),"existing-a");File.WriteAllText(Path.Combine(b,"a.txt"),"existing-b");
            var displayLog=new JobLog();
            await using var first=ArchiveJobSession.ForOwnedTestPackage(root,displayLog);await using var second=ArchiveJobSession.ForOwnedTestPackage(root,displayLog);await using var third=ArchiveReadSession.ForOwnedTestPackage(root);
            var start=Start(Extract(archive,a,"ask"));Check(first.Dispatch(Wire(start)).Success,"first job");ArchiveJobEvent prompt;do{prompt=await Next(first);Check(prompt.Terminal is null,"expected conflict not terminal "+prompt.Terminal?.Code);}while(prompt.Prompt is null);
            Check(first.Dispatch(Wire(Control(start,"pause"))).Success,"real pause control");Check(first.Dispatch(Wire(Control(start,"resume"))).Success,"real resume control");
            var other=Start(Extract(archive,b,"ask"));Check(second.Dispatch(Wire(other)).Success,"second job");ArchiveJobEvent otherPrompt;do{otherPrompt=await Next(second);Check(otherPrompt.Terminal is null,"second expected prompt");}while(otherPrompt.Prompt is null);
            Check(prompt.Prompt!.Display==new ArchiveJobPromptDisplay("a.txt",Path.Combine(a,"a.txt")) && otherPrompt.Prompt!.Display==new ArchiveJobPromptDisplay("a.txt",Path.Combine(b,"a.txt")),"two current jobs retain distinct same-size targets");
            Check(!prompt.Prompt.ToString().Contains(root) && !otherPrompt.Prompt.ToString().Contains(root),"nested prompt record redaction");
            var read=ArchiveProductReadTests.Command("test",path:archive);Check(!third.Dispatch(read).Success,"jobs and reads must share GLOBAL two reservations");
            var reply=new ArchiveJobReply{Ticket=prompt.Prompt!.Ticket with{Generation=99},Kind="conflict",Decision="overwrite",ApplyToAll=false};Check(!first.Dispatch(Wire(Control(start,"reply",reply))).Success,"stale ticket cannot approve");
            Check(first.Dispatch(Wire(Control(start,"cancel"))).Success,"cancel original prompt");var cancelled=await Finish(first);Check(cancelled.Outcome=="cancelled" && cancelled.FilesCommitted==0 && cancelled.CleanupComplete,"cancel cleanup "+cancelled.Code);Check(File.ReadAllText(Path.Combine(a,"a.txt"))=="existing-a","prior target preserved");
            var approve=new ArchiveJobReply{Ticket=otherPrompt.Prompt!.Ticket,Kind="conflict",Decision="skip",ApplyToAll=true};Check(second.Dispatch(Wire(Control(other,"reply",approve))).Success,"original finite conflict port");var skipped=await Finish(second);Check(skipped.Outcome=="succeeded_with_warnings" && skipped.FilesSkipped==1 && skipped.FilesCommitted==0 && skipped.CleanupComplete,"warning projection "+skipped.Code);
            Check(!first.Dispatch(Wire(Control(start,"reply",reply))).Success,"retired prompt cannot revive");
            Check(displayLog.Records.All(line=>!line.Contains(root) && !line.Contains("a.txt") && !line.Contains("existing-a")),"original job/runner sink does not log display payload");
        }finally{Directory.Delete(root,true);}
    }
    private static async Task<(ArchiveBrowserContext Context,ArchiveReadEntry[] Entries)> Browse(string root,string path) {
        await using var read=ArchiveReadSession.ForOwnedTestPackage(root);
        var wire=ArchiveProductReadTests.Command(path:path,version:2,limits:new(){BrowserContext=true});var identity=ArchiveReadWire.Parse(wire);Check(read.Dispatch(wire).Success,"browser admission");var entries=new List<ArchiveReadEntry>();
        while(true){var frame=(await read.Events.ReadAsync().AsTask().WaitAsync(TimeSpan.FromSeconds(20))).Payload.GetProperty("data").Deserialize<ArchiveReadEvent>(JsonDefaults.Options)!;
            if(frame.Batch is {} batch){entries.AddRange(batch.Entries);Check(read.Dispatch(ArchiveProductReadTests.Command("ack",identity.OperationId,identity.SessionId,identity.Generation,sequence:batch.Sequence,version:2)).Success,"bounded browser credit");}
            if(frame.Terminal is {} terminal){Check(terminal.Status=="succeeded" && terminal.Browser is not null && terminal.CleanupComplete,"browser context "+terminal.Code);return (terminal.Browser!,entries.ToArray());}
        }
    }
    public static async Task ActualSelectedZipSevenzRarAndChangedSource(){
        var root=Package();try {
            var archive=Path.Combine(root,"selection.zip");using(var zip=ZipFile.Open(archive,ZipArchiveMode.Create)){foreach(var name in new[]{"folder/","folder/empty/","folder/a.txt","other.txt"}){var e=zip.CreateEntry(name);if(!name.EndsWith('/')){using var w=new StreamWriter(e.Open());w.Write(name);}}}
            var sources=new List<string>{archive};
            var fixtures=Path.GetFullPath(Path.Combine(AppContext.BaseDirectory,"../../../../../rust/crates/nxtools-archive/tests/fixtures/upstream"));
            foreach(var fixture in new[]{"non-solid.7z","rar4.rar","rar5.rar"}){var path=Path.Combine(root,fixture);File.Copy(Path.Combine(fixtures,fixture),path);sources.Add(path);}
            await using var jobs=ArchiveJobSession.ForOwnedTestPackage(root);
            foreach(var path in sources){
                var browser=await Browse(root,path);
                var member=path==archive?browser.Entries.Single(e=>e.Kind=="Directory" && e.Name.TrimEnd('/')=="folder"):browser.Entries.FirstOrDefault(e=>e.Kind=="File" && e.Name.Contains('/'))??browser.Entries.First(e=>e.Kind=="File");
                var prefix=path==archive?"folder/":member.Name.Contains('/')?member.Name[..(member.Name.LastIndexOf('/')+1)]:null;
                var destination=Path.Combine(root,"selected-"+Guid.NewGuid());Directory.CreateDirectory(destination);
                var options=new ArchiveJobExtract{Strategy="here",SingleFileFolder=false,Conflict="skip",CopyMotw=false,Selection=new(browser.Context,[member.Ordinal],prefix)};var command=Start(new(){Kind="extract",Paths=[path],Destination=destination,Extract=options});
                Check(jobs.Dispatch(Wire(command)).Success,"selected admission");var terminal=await Finish(jobs);Check(terminal.Outcome=="succeeded" && terminal.FilesCommitted>=1 && terminal.CleanupComplete,"selected native terminal "+terminal.Code+" format "+browser.Context.Format);
                var files=Directory.GetFiles(destination,"*",SearchOption.AllDirectories);Check(files.Length==(int)terminal.FilesCommitted,"selected committed files only");
                var expected=path==archive?"a.txt":prefix is null?member.Name:member.Name[prefix.Length..];
                Check(files.Length==1 && Path.GetRelativePath(destination,files[0])==expected.Replace('/',Path.DirectorySeparatorChar) && (prefix is null || !Directory.Exists(Path.Combine(destination,prefix.TrimEnd('/')))),"selected output strips only its original prefix");
                if(path==archive)Check(File.ReadAllText(files[0])=="folder/a.txt" && Directory.Exists(Path.Combine(destination,"empty")),"selected directory expands descendants and keeps empty child");
            }
            var emptyArchive=Path.Combine(root,"empty-selected.zip");using(var zip=ZipFile.Open(emptyArchive,ZipArchiveMode.Create))zip.CreateEntry("folder/empty/");
            var emptyBrowser=await Browse(root,emptyArchive);var emptyTarget=Path.Combine(root,"empty-selected");Directory.CreateDirectory(emptyTarget);
            var emptyJob=Start(new(){Kind="extract",Paths=[emptyArchive],Destination=emptyTarget,Extract=new(){Strategy="here",SingleFileFolder=false,Conflict="skip",CopyMotw=false,Selection=new(emptyBrowser.Context,[emptyBrowser.Entries.Single().Ordinal],"folder/empty/")}});
            Check(jobs.Dispatch(Wire(emptyJob)).Success,"empty selected admission");var emptyTerminal=await Finish(jobs);
            Check(emptyTerminal.Outcome=="succeeded" && emptyTerminal.FilesCommitted==0 && Directory.GetFileSystemEntries(emptyTarget).Length==0,"receiver-owned empty directory has no nested duplicate");
            var outsideBrowser=await Browse(root,archive);var outsideTarget=Path.Combine(root,"outside-selected");Directory.CreateDirectory(outsideTarget);
            var outsideJob=Start(new(){Kind="extract",Paths=[archive],Destination=outsideTarget,Extract=new(){Strategy="here",SingleFileFolder=false,Conflict="skip",CopyMotw=false,Selection=new(outsideBrowser.Context,[outsideBrowser.Entries.Single(e=>e.Name=="other.txt").Ordinal],"folder/")}});
            Check(jobs.Dispatch(Wire(outsideJob)).Success,"outside-prefix admission");var outsideTerminal=await Finish(jobs);
            Check(outsideTerminal.Code=="source_changed" && outsideTerminal.FilesCommitted==0 && Directory.GetFileSystemEntries(outsideTarget).Length==0,"outside prefix refused before native output");
            var unicodePrefix=new string('界',86)+"/";var unicodeArchive=Path.Combine(root,"unicode-prefix.zip");
            using(var zip=ZipFile.Open(unicodeArchive,ZipArchiveMode.Create)){var entry=zip.CreateEntry(unicodePrefix+"a.txt");using var writer=new StreamWriter(entry.Open());writer.Write("unicode-prefix-payload");}
            var unicodeBrowser=await Browse(root,unicodeArchive);var unicodeTarget=Path.Combine(root,"unicode-selected");Directory.CreateDirectory(unicodeTarget);
            var unicodeJob=Start(new(){Kind="extract",Paths=[unicodeArchive],Destination=unicodeTarget,Extract=new(){Strategy="here",SingleFileFolder=false,Conflict="skip",CopyMotw=false,Selection=new(unicodeBrowser.Context,[unicodeBrowser.Entries.Single().Ordinal],unicodePrefix)}});
            Check(jobs.Dispatch(Wire(unicodeJob)).Success,"UTF16-safe selected directory prefix admitted");var unicodeTerminal=await Finish(jobs);
            Check(unicodeTerminal.Outcome=="succeeded" && File.ReadAllText(Path.Combine(unicodeTarget,"a.txt"))=="unicode-prefix-payload","selected prefix uses native UTF16 component budget");
            var duplicateArchive=Path.Combine(root,"duplicate-selected.zip");
            using(var zip=ZipFile.Open(duplicateArchive,ZipArchiveMode.Create))foreach(var text in new[]{"first-original","second-original"}){var entry=zip.CreateEntry("folder/same.txt");using var writer=new StreamWriter(entry.Open());writer.Write(text);}
            var duplicateBrowser=await Browse(root,duplicateArchive);var duplicateTarget=Path.Combine(root,"duplicate-selected");Directory.CreateDirectory(duplicateTarget);
            var duplicateJob=Start(new(){Kind="extract",Paths=[duplicateArchive],Destination=duplicateTarget,Extract=new(){Strategy="here",SingleFileFolder=false,Conflict="skip",CopyMotw=false,Selection=new(duplicateBrowser.Context,[duplicateBrowser.Entries[1].Ordinal],"folder/")}});
            Check(jobs.Dispatch(Wire(duplicateJob)).Success,"single colliding original admission");var duplicateTerminal=await Finish(jobs);
            Check(duplicateTerminal.Outcome=="succeeded" && File.ReadAllText(Path.Combine(duplicateTarget,"same.txt"))=="second-original","selected original ordinal output: "+duplicateTerminal.Outcome+" "+duplicateTerminal.Code);
            var sevenzDuplicate=Path.Combine(root,"ordinal-selected.7z");ArchiveVirtualTreeTests.SevenzOrdinalFixture(sevenzDuplicate);
            var sevenzDuplicateBrowser=await Browse(root,sevenzDuplicate);var sevenzDuplicateTarget=Path.Combine(root,"ordinal-selected");Directory.CreateDirectory(sevenzDuplicateTarget);
            var sevenzDuplicateJob=Start(new(){Kind="extract",Paths=[sevenzDuplicate],Destination=sevenzDuplicateTarget,Extract=new(){Strategy="here",SingleFileFolder=false,Conflict="skip",CopyMotw=false,Selection=new(sevenzDuplicateBrowser.Context,[2,3])}});
            Check(jobs.Dispatch(Wire(sevenzDuplicateJob)).Success,"7z original-ordinal selection admission");var sevenzDuplicateTerminal=await Finish(jobs);
            Check(sevenzDuplicateTerminal.Outcome=="succeeded" && sevenzDuplicateTerminal.FilesCommitted==2 && File.ReadAllText(Path.Combine(sevenzDuplicateTarget,"same.txt"))=="two" && new FileInfo(Path.Combine(sevenzDuplicateTarget,"empty-b.txt")).Length==0 && Directory.GetFiles(sevenzDuplicateTarget).Length==2,"7z selected original ordinals after interleaved empty records: "+sevenzDuplicateTerminal.Outcome+" "+sevenzDuplicateTerminal.Code);
            var original=await Browse(root,archive);File.Delete(archive);using(var replacement=ZipFile.Open(archive,ZipArchiveMode.Create)){replacement.CreateEntry("replacement.txt");}
            var changed=Path.Combine(root,"changed");Directory.CreateDirectory(changed);var stale=Start(new(){Kind="extract",Paths=[archive],Destination=changed,Extract=new(){Strategy="here",SingleFileFolder=false,Conflict="skip",CopyMotw=false,Selection=new(original.Context,[2],"folder/")}});Check(jobs.Dispatch(Wire(stale)).Success,"stale admitted before native identity");var denied=await Finish(jobs);Check(denied.Code=="source_changed" && denied.FilesCommitted==0 && denied.CleanupComplete && Directory.GetFiles(changed,"*",SearchOption.AllDirectories).Length==0,"native stale binding refusal "+denied.Code);
        }finally{Directory.Delete(root,true);}
    }
    public static async Task ActualReadmissionShortfallNoOutput(){
        var root=Package();try {
            var archive=Path.Combine(root,"budget.zip");using(var zip=ZipFile.Open(archive,ZipArchiveMode.Create)){var e=zip.CreateEntry("a.txt");using var w=new StreamWriter(e.Open());w.Write("payload");}
            var fixtures=Path.GetFullPath(Path.Combine(AppContext.BaseDirectory,"../../../../../rust/crates/nxtools-archive/tests/fixtures"));
            foreach(var source in new[]{archive,Path.Combine(fixtures,"independent.tar"),Path.Combine(fixtures,"independent.tar.gz"),Path.Combine(fixtures,"upstream","lzma.7z"),Path.Combine(fixtures,"upstream","rar5.rar")}){
                var destination=Path.Combine(root,"absent-"+Guid.NewGuid(),"output");await using var jobs=ArchiveJobSession.ForOwnedTestPackage(root);
                var request=Extract(source,destination) with {Limits=new(){MaxEntryBytes=1,MaxOutputBytes=1},Readmission=new(Guid.NewGuid(),null)};var command=Start(request);
                Check(jobs.Dispatch(Wire(command)).Success,"finite preflight admission");var terminal=await Finish(jobs);Check(terminal.Code=="resource_limit" && terminal.OutputShortfall is {Required.OutputBytes:>1} && terminal.FilesCommitted==0 && terminal.CleanupComplete && !Directory.Exists(destination),"native preflight no output or retry "+terminal.Code);
                var shortage=terminal.OutputShortfall!;Directory.CreateDirectory(destination);
                var approved=Start(request with{Limits=request.Limits with{MaxEntryBytes=shortage.Required.EntryBytes,MaxOutputBytes=shortage.Required.OutputBytes},Readmission=request.Readmission! with{ExpectedSource=shortage.Source}});
                Check(jobs.Dispatch(Wire(approved)).Success,"fresh source-bound output-only admission");var done=await Finish(jobs);
                Check(done.Outcome is "succeeded" or "succeeded_with_warnings" && done.FilesCommitted>0 && done.BytesCommitted==shortage.Required.OutputBytes && done.CleanupComplete,"approved native source-bound output "+done.Code);
            }
        }finally{Directory.Delete(root,true);}
    }
    private sealed class JobLog: NxTools.PlatformHost.Diagnostics.IPlatformLog {
        internal bool Throw;
        internal readonly System.Collections.Concurrent.ConcurrentQueue<string> Records=new();
        public void Write(string level,string name,Guid? correlationId=null,IReadOnlyDictionary<string,object?>? fields=null){Records.Enqueue(name+" "+correlationId+" "+JsonSerializer.Serialize(fields));if(Throw)throw new IOException("sink fixture");}
    }
    public static async Task ActualPasswordDiagnosticsAndNativeFailure(){
        var root=Package();try {
            var fixture=Path.GetFullPath(Path.Combine(AppContext.BaseDirectory,"../../../../../rust/crates/nxtools-archive/tests/fixtures/combo-ae2-store-256.zip"));var path=Path.Combine(root,"private-sentinel.zip");File.Copy(fixture,path);
            var log=new JobLog();await using var jobs=ArchiveJobSession.ForOwnedTestPackage(root,log);var destination=Path.Combine(root,"out");Directory.CreateDirectory(destination);var start=Start(Extract(path,destination));Check(jobs.Dispatch(Wire(start)).Success,"private interaction admission");
            ArchiveJobEvent prompt;do{prompt=await Next(jobs);Check(prompt.Terminal is null,"password preparation terminal "+prompt.Terminal?.Code);}while(prompt.Prompt is null);Check(prompt.Prompt.Kind=="password","original password prompt");
            var cancel=new ArchiveJobReply{Ticket=prompt.Prompt.Ticket,Kind="password",ApplyToAll=false};Check(jobs.Dispatch(Wire(Control(start,"reply",cancel))).Success,"null secret cancels original");var terminal=await Finish(jobs);Check(terminal.Outcome=="cancelled" && terminal.CleanupComplete && terminal.FilesCommitted==0,"private prompt cancel cleanup");
            var retry=Start(Extract(path,destination));Check(jobs.Dispatch(Wire(retry)).Success,"encrypted retry job");ArchiveJobEvent current;do{current=await Next(jobs);Check(current.Terminal is null,"encrypted preparation failed");}while(current.Prompt is null);
            var answer=new ArchiveJobReply{Ticket=current.Prompt.Ticket,Kind="password",ApplyToAll=false,Password=System.Text.Encoding.UTF8.GetBytes("synthetic-private-ZIP-secret")};Check(jobs.Dispatch(Wire(Control(retry,"reply",answer))).Success,"actual private password reply");var verified=await Finish(jobs);Check(verified.Outcome=="succeeded" && verified.FilesCommitted>0 && verified.CleanupComplete,"private encrypted extraction "+verified.Code);
            Check(log.Records.All(r=>!r.Contains("synthetic-private-ZIP-secret")),"secret leaked to production diagnostics");
            Check(log.Records.Count(r=>r.StartsWith("archive.job.terminal "))==2 && log.Records.Any(r=>r.StartsWith("archive.job.accepted ")) && log.Records.Any(r=>r.StartsWith("archive.job.started ")) && log.Records.All(r=>!r.Contains(root) && !r.Contains("private-sentinel") && !r.Contains("资料")),"correlated low-noise diagnostics privacy");
            log.Throw=true;var missing=Start(new(){Kind="test",Paths=[Path.Combine(root,"absent-sentinel.zip")]});Check(!jobs.Dispatch(Wire(missing)).Success,"missing source rejected during native admission");var denied=await Finish(jobs);Check(denied.Outcome=="rejected" && denied.Code=="source_unavailable" && denied.NativeErrorCode==2 && denied.CleanupComplete,"native owner code survives admission rejection and throwing sink "+denied.Code);
        }finally{Directory.Delete(root,true);}
    }
    public static async Task ActualCancelAfterPublicationRetainsNativeFacts(){
        var root=Package();try {
            var archive=Path.Combine(root,"publication.zip");using(var zip=ZipFile.Open(archive,ZipArchiveMode.Create)){var e=zip.CreateEntry("a.txt");using var w=new StreamWriter(e.Open());w.Write("published");}
            var destination=Path.Combine(root,"out");Directory.CreateDirectory(destination);await using var jobs=ArchiveJobSession.ForOwnedTestPackage(root);var start=Start(Extract(archive,destination));var cancel=false;
            jobs.ProbeOutputCommitForFixture(stage=>{if(stage=="native_closed"&&!cancel){cancel=true;Check(jobs.Dispatch(Wire(Control(start,"cancel"))).Success,"late cancel accepted");}});
            Check(jobs.Dispatch(Wire(start)).Success,"publication admission");var terminal=await Finish(jobs);Check(cancel && terminal.Outcome=="cancelled" && terminal.Code=="cancelled_with_committed_output" && terminal.FilesCommitted==1 && terminal.BytesCommitted==9 && terminal.CleanupComplete,"native committed truth outranks cancellation "+terminal.Code);Check(File.ReadAllText(Path.Combine(destination,"a.txt"))=="published","publication retained");
        }finally{Directory.Delete(root,true);}
    }
    public static async Task ActualAllCreateFormatsAndLinkWarnings(){
        var root=Package();try {
            var source=Path.Combine(root,"a.txt");File.WriteAllText(source,"seven-bytes");var destination=Path.Combine(root,"created");Directory.CreateDirectory(destination);await using var jobs=ArchiveJobSession.ForOwnedTestPackage(root);
            foreach(var format in new[]{"seven_z","tar","tgz","txz","gz","xz"}){
                var command=Start(new(){Kind="create",Paths=[source],Destination=destination,Create=new(){Format=format,Level=format=="tar"?null:"fast",Solid=format=="seven_z"?false:null,EncryptHeader=format=="seven_z"?false:null,StripSingleRoot=false,ExcludePatterns=[],TestAfterCreate=false,Name="out."+format}});Check(jobs.Dispatch(Wire(command)).Success,"format create admission "+format);var terminal=await Finish(jobs);Check(terminal.Outcome=="succeeded" && terminal.FilesCommitted==1 && terminal.CleanupComplete,"format native create "+format+" "+terminal.Code);
                var test=Start(new(){Kind="test",Paths=[Path.Combine(destination,"out."+format)]});Check(jobs.Dispatch(Wire(test)).Success,"format test admission");var verified=await Finish(jobs);Check(verified.Outcome=="succeeded" && verified.FilesVerified==1 && verified.BytesVerified==11 && verified.CleanupComplete,"created format test "+format+" "+verified.Code);
            }
            var tar=Path.Combine(root,"links.tar");File.Copy(Path.GetFullPath(Path.Combine(AppContext.BaseDirectory,"../../../../../rust/crates/nxtools-archive/tests/fixtures/independent.tar")),tar);
            var output=Path.Combine(root,"tar-output");Directory.CreateDirectory(output);var extract=Start(Extract(tar,output));Check(jobs.Dispatch(Wire(extract)).Success,"TAR link admission");var warning=await Finish(jobs);Check(warning.Outcome=="succeeded_with_warnings" && warning.FilesSkipped==1 && warning.FilesCommitted==1 && warning.CleanupComplete && !File.Exists(Path.Combine(output,"links","link")),"special/link warning retained "+warning.Code);
            var empty=Path.Combine(root,"empty.zip");using(var zip=ZipFile.Open(empty,ZipArchiveMode.Create)){}var absent=Path.Combine(root,"empty-absent");var none=Start(Extract(empty,absent));Check(jobs.Dispatch(Wire(none)).Success,"empty admission");var done=await Finish(jobs);Check(done.Outcome=="succeeded" && done.FilesCommitted==0 && done.CleanupComplete && !Directory.Exists(absent),"empty archive created spurious output");
        }finally{Directory.Delete(root,true);}
    }
    public static async Task ActualRiskAndPausePromptTimeout(){
        var root=Package();try {
            var archive=Path.Combine(root,"risk.zip");using(var zip=ZipFile.Open(archive,ZipArchiveMode.Create)){var e=zip.CreateEntry("a.bin",CompressionLevel.SmallestSize);using var output=e.Open();output.Write(new byte[8192]);}
            var destination=Path.Combine(root,"out");Directory.CreateDirectory(destination);await using var jobs=ArchiveJobSession.ForOwnedTestPackage(root);jobs.ConfigureControlFixture(2000,1024,2);var start=Start(Extract(archive,destination));Check(jobs.Dispatch(Wire(start)).Success,"risk admission");ArchiveJobEvent prompt;do{prompt=await Next(jobs);Check(prompt.Terminal is null,"risk terminal before original prompt "+prompt.Terminal?.Code);}while(prompt.Prompt is null);Check(prompt.Prompt.Kind=="risk" && prompt.Prompt.ApprovedLimit==(32ul<<30),"exact immutable risk ceiling");
            Check(jobs.Dispatch(Wire(Control(start,"pause"))).Success,"pause original worker");await Task.Delay(2300);Check(jobs.Dispatch(Wire(Control(start,"resume"))).Success,"pause/prompt wait incorrectly consumed running timeout");
            var answer=new ArchiveJobReply{Ticket=prompt.Prompt.Ticket,Kind="risk",ApplyToAll=false,ApprovedLimit=prompt.Prompt.ApprovedLimit};Check(jobs.Dispatch(Wire(Control(start,"reply",answer))).Success,"risk original reply");var terminal=await Finish(jobs);Check(terminal.Outcome=="succeeded" && terminal.FilesCommitted==1 && terminal.BytesCommitted==8192 && terminal.ElapsedMs>=2300 && terminal.CleanupComplete,"risk/pause running-time semantics "+terminal.Code);
            var seven=Path.Combine(root,"risk.7z");File.Copy(Path.GetFullPath(Path.Combine(AppContext.BaseDirectory,"../../../../../rust/crates/nxtools-archive/tests/fixtures/interop/x86-bcj-lzma2.7z")),seven);
            var sevenOutput=Path.Combine(root,"seven-output");Directory.CreateDirectory(sevenOutput);await using var sevenJobs=ArchiveJobSession.ForOwnedTestPackage(root);sevenJobs.ConfigureControlFixture(2000,1,1);
            var sevenStart=Start(Extract(seven,sevenOutput));Check(sevenJobs.Dispatch(Wire(sevenStart)).Success,"7z risk admission");ArchiveJobEvent sevenPrompt;do{sevenPrompt=await Next(sevenJobs);Check(sevenPrompt.Terminal is null,"7z original risk prompt "+sevenPrompt.Terminal?.Code);}while(sevenPrompt.Prompt is null);
            Check(sevenPrompt.Prompt.Kind=="risk"&&sevenPrompt.Prompt.ApprovedLimit==(32ul<<30)&&Directory.GetFiles(sevenOutput,"*",SearchOption.AllDirectories).Length==0,"7z meaningful independent-block ratio before output");
            var sevenReply=new ArchiveJobReply{Ticket=sevenPrompt.Prompt.Ticket,Kind="risk",ApplyToAll=false,ApprovedLimit=sevenPrompt.Prompt.ApprovedLimit};Check(sevenJobs.Dispatch(Wire(Control(sevenStart,"reply",sevenReply))).Success,"7z original finite risk reply");
            var sevenDone=await Finish(sevenJobs);Check(sevenDone.Outcome=="succeeded"&&sevenDone.FilesCommitted==1&&sevenDone.BytesCommitted==4096&&sevenDone.CleanupComplete,"7z actual native risk publication "+sevenDone.Code);
        }finally{Directory.Delete(root,true);}
    }
    public static async Task ActualUniqueDestinationFolder(){
        var root=Package();try{
            var archive=Path.Combine(root,"named.zip");using(var zip=ZipFile.Open(archive,ZipArchiveMode.Create)){foreach(var name in new[]{"a.txt","b.txt"}){var entry=zip.CreateEntry(name);using var writer=new StreamWriter(entry.Open());writer.Write(name);}}
            var output=Path.Combine(root,"out");Directory.CreateDirectory(Path.Combine(output,"named"));File.WriteAllText(Path.Combine(output,"named","foreign.txt"),"keep");
            await using var jobs=ArchiveJobSession.ForOwnedTestPackage(root);
            foreach(var strategy in new[]{"name","smart"}){var command=Start(Extract(archive,output) with{Extract=new(){Strategy=strategy,SingleFileFolder=false,Conflict="skip",CopyMotw=false}});Check(jobs.Dispatch(Wire(command)).Success,"unique destination admission");var terminal=await Finish(jobs);Check(terminal.Outcome=="succeeded" && terminal.FilesCommitted==2 && terminal.CleanupComplete,"unique destination terminal "+terminal.Code);
                var wire=JsonSerializer.SerializeToElement(terminal,JsonDefaults.Options);
                Check(wire.TryGetProperty("result_location",out var location) && location.GetProperty("action").GetString()=="open" && location.GetProperty("target").GetString()==Path.Combine(output,strategy=="name"?"named (2)":"named (3)"),"actual native Name/Smart collision result location must survive terminal");
            }
            Check(!File.Exists(Path.Combine(output,"named","a.txt")) && File.ReadAllText(Path.Combine(output,"named","foreign.txt"))=="keep","Name/Smart must not merge existing directory");
            Check(File.ReadAllText(Path.Combine(output,"named (2)","a.txt"))=="a.txt" && File.ReadAllText(Path.Combine(output,"named (3)","b.txt"))=="b.txt","finite unique folders preserve all outputs");
            foreach(var shape in new[]{"here_many","here_file","here_directory","smart_directory"}) {
                var selected=Path.Combine(root,shape+".zip");
                using(var zip=ZipFile.Open(selected,ZipArchiveMode.Create)) {
                    foreach(var name in shape=="here_many"?new[]{"first.txt","second.txt"}:shape=="here_file"?new[]{"only.txt"}:new[]{"folder/a.txt","folder/b.txt"}) {var entry=zip.CreateEntry(name);using var writer=new StreamWriter(entry.Open());writer.Write("payload");}
                }
                var target=Path.Combine(root,shape);Directory.CreateDirectory(target);
                var command=Start(Extract(selected,target) with{Extract=new(){Strategy=shape.StartsWith("smart",StringComparison.Ordinal)?"smart":"here",SingleFileFolder=false,Conflict="skip",CopyMotw=false}});
                Check(jobs.Dispatch(Wire(command)).Success,"result shape admission");var terminal=await Finish(jobs);
                var expected=shape=="here_many"?target:Path.Combine(target,shape=="here_file"?"only.txt":"folder");
                Check(terminal.Outcome=="succeeded" && terminal.ResultLocation?.Target==expected && terminal.ResultLocation.Action==(shape=="here_file"?"select_in_explorer":"open"),"native Here/Smart sole directory/file/multiple result location "+shape);
            }
        }finally{Directory.Delete(root,true);}
    }
    public static async Task ActualEmptyDirectoryResultLocation() {
        var root=Package();try {
            await using var jobs=ArchiveJobSession.ForOwnedTestPackage(root);
            var cases=0;
            foreach(var strategy in new[]{"here","name","smart"})
            foreach(var shape in new[]{"sole","multiple","nested"}) {
                var archive=Path.Combine(root,strategy+"-"+shape+".zip");
                var members=shape=="sole"?new[]{"empty/"}:shape=="multiple"?new[]{"first/","second/"}:new[]{"outer/inner/deep/"};
                using(var zip=ZipFile.Open(archive,ZipArchiveMode.Create))foreach(var member in members)zip.CreateEntry(member);
                var destination=Path.Combine(root,strategy+"-"+shape);Directory.CreateDirectory(destination);
                var stem=Path.GetFileNameWithoutExtension(archive);
                var wrapped=strategy=="name" || strategy=="smart" && shape=="multiple";
                if(wrapped)Directory.CreateDirectory(Path.Combine(destination,stem));
                // Repeat Name/Smart wrappers to prove the held native (2)/(3) result, not a path guess.
                foreach(var attempt in wrapped?new[]{2,3}:new[]{1}) {
                    var command=Start(Extract(archive,destination) with{Extract=new(){Strategy=strategy,SingleFileFolder=false,Conflict="skip",CopyMotw=false}});
                    Check(jobs.Dispatch(Wire(command)).Success,"empty directory worker admission");
                    var terminal=await Finish(jobs);
                    var output=wrapped?Path.Combine(destination,stem+" ("+attempt+")"):destination;
                    Check(members.All(member=>Directory.Exists(Path.Combine(output,member.TrimEnd('/').Replace('/',Path.DirectorySeparatorChar)))),"real worker did not create empty directories");
                    Check(terminal.Outcome=="succeeded" && terminal.CleanupComplete && terminal.FilesCommitted==0 && terminal.BytesCommitted==0 && terminal.Journal is {Count:0},"directory-only native terminal must retain zero file commits "+terminal.Code);
                    var expected=wrapped || shape=="multiple"?output:Path.Combine(output,shape=="sole"?"empty":"outer");
                    Check(terminal.ResultLocation is {Action:"open"} location && location.Target==expected,
                        "actual empty directories exist but worker terminal result location is "+(terminal.ResultLocation?.Target??"NULL")+" for "+strategy+"/"+shape+"/"+attempt);
                    Check(Directory.GetFiles(destination,"*",SearchOption.AllDirectories).Length==0,"directory-only extraction invented files");
                    Check(!jobs.Dispatch(Wire(command)).Success && !jobs.Events.TryRead(out _),"directory terminal must be once-only");
                    ExportDirectoryTerminal(strategy+"-"+shape+"-"+attempt,terminal);
                    cases++;
                }
            }
            Console.WriteLine("EMPTY-DIRECTORY worker terminal cases="+cases);
        }finally{Directory.Delete(root,true);}
    }
    public static async Task ActualEmptyDirectoryNoOutputAndTerminalGuards() {
        var root=Package();try {
            var empty=Path.Combine(root,"empty.zip");using(var zip=ZipFile.Open(empty,ZipArchiveMode.Create)){}
            await using var jobs=ArchiveJobSession.ForOwnedTestPackage(root);
            foreach(var strategy in new[]{"here","name","smart"})
            foreach(var present in new[]{false,true}) {
                var destination=Path.Combine(root,"zero-"+strategy+"-"+present);
                if(present)Directory.CreateDirectory(destination);
                var command=Start(Extract(empty,destination) with{Extract=new(){Strategy=strategy,SingleFileFolder=false,Conflict="skip",CopyMotw=false}});
                Check(jobs.Dispatch(Wire(command)).Success,"zero-output worker admission");var terminal=await Finish(jobs);
                Check(terminal.Outcome=="succeeded" && terminal.CleanupComplete && terminal.FilesCommitted==0 && terminal.ResultLocation is null && Directory.Exists(destination)==present,"true zero-output archive must not locate or create destination");
                if(present)Check(Directory.GetFileSystemEntries(destination).Length==0,"zero-output archive created wrapper");
                ExportDirectoryTerminal("zero-"+strategy+"-"+present,terminal);
            }
            // Preparation effects alone (including a collision wrapper) do not represent completed output.
            var preparedPath=Path.Combine(root,"prepared","base");
            using(var prepared=ArchiveOutputSession.Prepare(preparedPath,Guid.NewGuid())) {
                prepared.CreatePreparedRoot();Check(prepared.ResultLocation() is null,"prepared base is not successful output");
                prepared.CreateExclusiveDirectory("wrapper");Check(prepared.ResultLocation() is null,"prepared wrapper is not completed archive output");
                prepared.EnsureDirectory("wrapper/empty");
                Check(prepared.ResultLocation()?.Target==Path.Combine(preparedPath,"wrapper"),"completed native directory must locate through held wrapper");
                var moved=false;try{Directory.Move(Path.Combine(preparedPath,"wrapper"),Path.Combine(preparedPath,"moved"));moved=true;}catch(IOException){}
                Check(!moved && prepared.ResultLocation()?.Target==Path.Combine(preparedPath,"wrapper"),"result directory must remain held by original native owner");
            }
            var unfinishedPath=Path.Combine(root,"unfinished");
            using(var unfinished=ArchiveOutputSession.Prepare(unfinishedPath,Guid.NewGuid())) {
                unfinished.CreatePreparedRoot();var token=unfinished.BeginFile("ancestry/file.txt");unfinished.Write(token,new byte[]{1});
                Check(unfinished.ResultLocation() is null,"uncommitted file ancestry is not completed directory output");
                Check(unfinished.Cancel(token).Category=="partial_removed" && unfinished.ResultLocation() is null,"cleaned uncommitted ancestry must not locate");
            }
            foreach(var mode in new[]{"failed","cancelled","unknown"}) {
                var archive=Path.Combine(root,mode+".zip");
                using(var zip=ZipFile.Open(archive,ZipArchiveMode.Create)) {zip.CreateEntry("empty/");using var writer=new StreamWriter(zip.CreateEntry("file.txt").Open());writer.Write("incoming");}
                var destination=Path.Combine(root,mode);Directory.CreateDirectory(destination);
                var target=Path.Combine(destination,"file.txt");File.WriteAllText(target,"keep");
                await using var guarded=ArchiveJobSession.ForOwnedTestPackage(root);
                var command=Start(Extract(archive,destination,"ask") with{Extract=new(){Strategy="here",SingleFileFolder=false,Conflict="ask",CopyMotw=false}});
                // Ordinary output closes the final name after metadata; there is no rename checkpoint.
                if(mode=="unknown")guarded.ProbeOutputCommitForFixture(stage=>{
                    if(stage=="metadata_applied")throw new ArchiveOutputException("close_file",64,ArchiveCommitState.CommitOutcomeUnknown);
                });
                Check(guarded.Dispatch(Wire(command)).Success,"guarded worker admission");
                ArchiveJobEvent prompt;do{prompt=await Next(guarded);Check(prompt.Terminal is null,"expected conflict after directory output");}while(prompt.Prompt is null);
                Check(Directory.Exists(Path.Combine(destination,"empty")),"guard must run after actual directory output");
                if(mode=="failed")File.WriteAllText(target,"changed");
                using var held=mode=="failed"?File.Open(target,FileMode.Open,FileAccess.Read,FileShare.Read):null;
                if(mode=="cancelled")Check(guarded.Dispatch(Wire(Control(command,"cancel"))).Success,"cancel original worker");
                else {
                    Check(guarded.Dispatch(Wire(Control(command,"reply",new(){Ticket=prompt.Prompt!.Ticket,Kind="conflict",Decision="overwrite",ApplyToAll=false}))).Success,"original conflict approval");
                }
                var terminal=await Finish(guarded);
                var code=mode=="failed"?"open_component":mode=="cancelled"?"cancelled":"commit_outcome_unknown";
                Check(terminal.Outcome==(mode=="cancelled"?"cancelled":"failed") && terminal.Code==code && terminal.CleanupComplete && terminal.FilesCommitted==0 && terminal.BytesCommitted==0,"actual directory output must not rewrite failure/cancel/unknown terminal "+mode+":"+terminal.Code);
                Check(terminal.ResultLocation is {Action:"open"} location && location.Target==Path.Combine(destination,"empty"),"retained actual directory location lost on "+mode);
                Check(Directory.GetFiles(destination,".nxpart-*").Length==0,"ordinary extraction staged a sibling partial");
                if(mode=="unknown") {
                    Check(terminal.CommitState=="CommitOutcomeUnknown" && terminal.NativeErrorCode==64,"unknown native ownership facts changed");
                    Check(!File.Exists(target) && terminal.Journal is [{ Replaced:true, Published:false, Cleanup:"partial_removed" }],"incomplete replacement cleanup lost");
                } else {
                    if(mode=="failed")Check(terminal.NativeErrorCode==32 && terminal.CommitState=="FailedBeforeCommit","sharing violation did not block overwrite");
                    Check(File.ReadAllText(target)==(mode=="failed"?"changed":"keep"),"guarded existing target changed");
                }
                ExportDirectoryTerminal("guard-"+mode,terminal);
                Check(!guarded.Events.TryRead(out _),"duplicate guarded terminal");
            }
            Console.WriteLine("EMPTY-DIRECTORY no-output cases=6 preparation=3 terminal-guards=3");
        }finally{Directory.Delete(root,true);}
    }

    internal static async Task ProductionJobsAdmitUnlimitedTimeoutAndPreserveFixtureOverride()
    {
        var root = Package();
        try {
            var source = Path.Combine(root, "input.txt"); File.WriteAllText(source, "hello-timeout-0");
            var output = Path.Combine(root, "out"); Directory.CreateDirectory(output);

            // 1. Direct non-Job ArchiveWorkerRunner still rejects TimeoutMs == 0.
            var rejected = new List<ArchiveWorkerEvent>();
            using (var directRunner = ArchiveWorkerRunner.ForPackage(rejected.Add)) {
                Check(!directRunner.Start(new(Guid.NewGuid(), "create_zip", source, 0,
                    new { max_entries = 100 }, OutputRoot: output, CreateName: "direct.zip",
                    CompressionLevel: "normal", TimeoutMs: 0, ZipOptions: new("deflate", "none"))),
                    "non-Job direct worker must still reject TimeoutMs == 0");
                Check(rejected.Single().Category == "invalid_request", "direct TimeoutMs == 0 rejected as invalid_request");
            }

            // 2. Production ArchiveJobSession admits create_7z and test with TimeoutMs == 0 (no 30s hard kill).
            await using var jobs = ArchiveJobSession.ForOwnedTestPackage(root);
            var createCmd = Start(new() {
                Kind = "create", Paths = [source], Destination = output, Codepage = 0, Limits = new(),
                Create = new() { Format = "seven_z", Level = "fast", Name = "created.7z", StripSingleRoot = false, TestAfterCreate = false, ExcludePatterns = [] }
            });
            Check(jobs.Dispatch(Wire(createCmd)).Success, "production create_7z admitted with TimeoutMs == 0");
            var createTerminal = await Finish(jobs);
            Check(createTerminal.Outcome == "succeeded" && createTerminal.FilesCommitted == 1 && createTerminal.CleanupComplete,
                $"production create_7z succeeded: outcome={createTerminal.Outcome} code={createTerminal.Code}");

            var createdArchive = Path.Combine(output, "created.7z");
            var testCmd = Start(new() {
                Kind = "test", Paths = [createdArchive], Codepage = 0, Limits = new()
            });
            Check(jobs.Dispatch(Wire(testCmd)).Success, "production test admitted with TimeoutMs == 0");
            var testTerminal = await Finish(jobs);
            Check(testTerminal.Outcome == "succeeded" && testTerminal.FilesVerified == 1 && testTerminal.CleanupComplete,
                $"production test succeeded: outcome={testTerminal.Outcome} code={testTerminal.Code}");

            // 3. ConfigureControlFixture still overrides TimeoutMs for short-timeout test fixtures.
            await using var fixtureJobs = ArchiveJobSession.ForOwnedTestPackage(root);
            fixtureJobs.ConfigureControlFixture(15000);
            var secondTest = Start(new() {
                Kind = "test", Paths = [createdArchive], Codepage = 0, Limits = new()
            });
            Check(fixtureJobs.Dispatch(Wire(secondTest)).Success, "fixture-overridden timeout job admitted");
            var secondTerminal = await Finish(fixtureJobs);
            Check(secondTerminal.Outcome == "succeeded" && secondTerminal.CleanupComplete, "fixture-overridden timeout job completed");
        } finally { Directory.Delete(root, true); }
    }
}
