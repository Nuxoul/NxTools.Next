# Quicker action-authoring reference

## Reading map

| Topic | Reference |
| --- | --- |
| Editor, steps, variables, save/run and source anchors | This document, Q01–Q19 |
| Trigger configuration, supplied context, associations and return channels | [Invocation and context](quicker-triggers.md) |
| All event dictionaries, configuration defaults and provider start/stop | [Event schemas and lifecycle](quicker-events.md) |
| Gestures, circle menu, advanced mouse, floating/dashboard, screenshot, HTTP server and URI companion | [Secondary entry boundaries](quicker-secondary-entries.md) |
| Internal/global/shared subprograms, interfaces, scopes and calls | [Reusable subprograms](quicker-subprograms.md) |
| Complete139-node registry roster, parameter dispatch,31text tools and15form-control families | [Nodes and controls](quicker-nodes.md) |
| Per-node input/output key declarations and normal-export coordinates | [Parameter-key evidence](quicker-node-ports.md) |
| Coverage definitions, actual desktop evidence and outstanding native acceptance | [Coverage and limitations](quicker-coverage.md) |
| Chinese author workflow and NxTools design implications | [UX analysis](../ui/quicker-workflow-ux-analysis.md) |
| Features suitable for Other Tools, existing overlap and recommended priority | [Other Tools opportunity study](../ui/quicker-other-tools-opportunities.md) |

## Inspected installation and method

Source installation: `C:\Program Files\Quicker`. Main assembly/file version: **Quicker1.45.5.0**. Inspected managed inputs are `Quicker.exe`, `Quicker.Public.dll`, `Quicker.Common.dll`, plus `QuickerStarter.exe` and `Quicker.3rd.dll` for companion IPC and inherited HTTP request/response boundaries.

Tool: `D:\Tool\dnSpy-net-win64\dnSpy.Console.exe`. Static project export produced three projects,2667 C# files and315 XAML files. A separate main-assembly export with hidden members enabled recovered compiler-generated closures and async state machines. These are decompiler projects, not original source or verified rebuildable projects.

Reproduction, with temporary output outside the repository:

```powershell
$referenceRoot = 'C:\Program Files\Quicker'
$analysisRoot = Join-Path $env:PI_SCRATCH_DIR 'quicker-reference'
& 'D:\Tool\dnSpy-net-win64\dnSpy.Console.exe' --no-sln --threads 1 --no-color `
    --asm-path $referenceRoot -o (Join-Path $analysisRoot 'decompiled') `
    (Join-Path $referenceRoot 'Quicker.exe') `
    (Join-Path $referenceRoot 'Quicker.Public.dll') `
    (Join-Path $referenceRoot 'Quicker.Common.dll')
& 'D:\Tool\dnSpy-net-win64\dnSpy.Console.exe' --no-sln --no-resources --no-resx `
    --show-all --no-anon-methods --threads 1 --no-color --asm-path $referenceRoot `
    -o (Join-Path $analysisRoot 'expanded') (Join-Path $referenceRoot 'Quicker.exe')
& 'D:\Tool\dnSpy-net-win64\dnSpy.Console.exe' --no-sln --no-resources --no-resx `
    --show-all --no-anon-methods --threads 1 --no-color --asm-path $referenceRoot `
    -o (Join-Path $analysisRoot 'starter') (Join-Path $referenceRoot 'QuickerStarter.exe')
& 'D:\Tool\dnSpy-net-win64\dnSpy.Console.exe' --no-sln --no-resources --no-resx `
    --show-all --no-anon-methods --threads 1 --no-color --asm-path $referenceRoot `
    -o (Join-Path $analysisRoot 'thirdparty') (Join-Path $referenceRoot 'Quicker.3rd.dll')
```


## Source map

Paths below are relative to the normal export root. Main-assembly files without resources in the expanded export generally use `.cs` instead of `.xaml.cs`. Line coordinates locate this export; type/method tokens and resource identities are the durable lookup anchors.

| ID | Entry / exported file | Verified role and lookup anchor |
| --- | --- | --- |
| Q01 | `Quicker/Quicker/Domain/Services/ActionEditMgr.cs` | `Quicker.Domain.Services.ActionEditMgr.EditAction`, `0x06008A85`; ordinary versus XAction routing, existing editor lookup by profile/row/column, independent Show/Activate. Normal export238–248,387–437; expanded445–453 and Closed callback2825 onward. |
| Q02 | `Quicker/Quicker/View/X/ActionDesignerWindow.xaml` and `.xaml.cs` | Main `Quicker.View.X.ActionDesignerWindow`, distinct from the legacy CompositeActionParamEditor. XAML16–24 declares1400×700/min600×540;48–59 and368–375 declare proportional splits;759–777 contains Save/Cancel. |
| Q03 | `Quicker/Quicker/View/X/ActionToolbox.cs`; `Quicker/Quicker/View/X/Controls/TreeActionToolboxControl.xaml.cs` | Flat/favorites/category versus tree palettes, query handling and CreateStep dispatch. Designer276–317; toolbox467–473,716–720,903–909; tree227–265. |
| Q04 | `Quicker/Quicker/View/X/Nodes/{StepListControl,StepNodeControl}.cs`; `Quicker/Quicker/View/X/ActionStepsWrapper.cs`; `Quicker/Quicker/App.xaml` | Recursive IfList/ElseList presentation, selection, context commands, double-click edit, Alt-disable, copy/paste and drag restrictions. List817–1117,1736–2149; node173–218; wrapper357–373; App6011–6575. |
| Q05 | `Quicker/Quicker/View/X/ActionStepEditorWindow.cs` | `Quicker.View.X.ActionStepEditorWindow`, type `0x02000DE7`; constructor `0x06007B0D`, form build `0x06007B16`, Save `0x06007B1F`. Cloned step draft, shared variable collection, conditional fields, visible-field collection and duplicate-output checks. |
| Q06 | `Quicker/View/X/StepEditor/actionstepeditorwindow.xaml` | Preserved URI `/Quicker;component/view/x/stepeditor/actionstepeditorwindow.xaml`. Input/general/advanced/output sections125–247; common note/disable/delay and Save/Cancel276–373. |
| Q07 | `Quicker/Quicker/View/X/Nodes/InputParamEditorControl.cs`; `Quicker/Quicker/View/X/StepEditor/ParamEditors/VarAndValueParamEditor.cs`; `Quicker/Quicker/View/Controls/CodeEditor.cs` | Parameter defaults/editor dispatch; stored VarKey versus textual Value; mode changes. Input type `0x02000E3B`; value editor `0x02000E07`, GetParamValue `0x06007C50`; CodeEditor.ToggleInputMode `0x0600839E`. |
| Q08 | `Quicker/Quicker/View/X/VariableSelector.cs`; `Quicker/Quicker/View/X/StepEditor/ParamEditors/ParamVariableSelector.cs`; `Quicker/Quicker/View/X/XActionUiHelper.cs` | Output picker versus input picker, dict-key mapping, explicit create-and-map. Output type `0x02000DE1`; input selector `0x02000E04`; CreateVariable `0x06007BB4`. The output-form builder passes null type filters. |
| Q09 | `Quicker/Quicker/View/X/VariableEditorWindow.xaml.cs`; `Quicker/Quicker/View/X/Controls/VariableListControl.xaml` and `.xaml.cs` | Variable definitions, defaults, flags, tags, filtering/order and row indicators. Variable type `0x02000DF0`; list type `0x02000E60`; expanded variable Save MoveNext `0x06007BA4`,1124–1304. |
| Q10 | `Quicker/Quicker/Domain/Actions/X/StepRunners/{IStepRunner,IStepRunningInfo,StepInParamDef,StepOutParamDef}.cs` | Runner metadata and execution/parameter contracts. IStepRunner type `0x020011A8`; input definition `0x020011AB`; output definition `0x020011AE`. |
| Q11 | `Quicker/Quicker/Domain/Actions/X/BuiltinRunners/{GetSelectedTextStep,GetClipboardTextStep,GetSysInfoStep}.cs` | Selected text, live Clipboard formats and system/action information are distinct operations. Selected-text type `0x020011E4`; metadata initializer `0x0600A0A0`; Execute `0x0600A09C`; expanded closure `0x0600A0A4`,459–608. System-info Execute `0x0600A653`. |
| Q12 | `Quicker/Quicker/Domain/Actions/ActionExecuteContext.cs`; `Quicker/Quicker/Domain/Actions/Runtime/ActionTrigger.cs`; `Quicker.Public/Quicker/Public/Entities/ActionExtraContextData.cs` | Action implementation, trigger identity, parent/root contexts, InputParam and extra context are separate. Context constructors `0x06009BCB/0x06009BCC`; ExtraData type `0x02000078`. |
| Q13 | `Quicker/Quicker/Domain/Actions/X/XActionHelper.cs`; `Quicker/Quicker/Domain/Actions/Debugging/HtmlActionLogger.cs` | Input resolution, output mapping, common failure handling and debug input/output records. Common synchronous action wrapper `0x06009D73`,1105–1212; logger281–338. |
| Q14 | Expanded `Quicker/Quicker/View/X/ActionDesignerWindow.cs` | Save MoveNext `0x06007958`,6171–6265; save-without-close `0x0600796C`,6822 onward; close MoveNext `0x0600798A`,7722–7812; run MoveNext `0x06007999`,8145–8238. |
| Q15 | `Quicker.Common/ActionType.cs`; `Quicker.Public/Quicker/Public/Searching/QueryContext.cs`; `Quicker/Quicker/Domain/Searching/Actions/QuickerActionSearchPlugin.cs` | Action implementation kind is not a feature destination. Search query/session/modifiers are separate from action execution context; the action-search caller explicitly passes ActiveWindowBeforeSearch. |
| Q16 | Expanded `Quicker/Quicker/Domain/History/{HistoryManager,SizedStack}.cs` | HistoryManager `0x02001122`, Add/Undo/Redo `0x0600992C/0x06009930/0x06009931`; SizedStack `0x02001123`, Push `0x06009938`,21–27 enforces supplied capacity. |
| Q17 | Expanded `Quicker/Quicker/View/X/{ActionAutoBackup,ActionDesignerWindow}.cs` | ActionAutoBackup `0x02000D97`, constructor `0x060077FB`; designer history restore1510, complete-draft sync1624, qka1658, throttled backup2466/explicit backup2482. |
| Q18 | Expanded `Quicker/Quicker/View/X/Nodes/StepListControl.cs` | `<RunSelectedSteps>d__40.MoveNext`, `0x06007DC1`,6220–6358; selected-step temporary action, comment-URL branch and actual ExecuteAction. |
| Q19 | `Quicker/Quicker/Domain/Actions/X/StepRunners/StepRunnerRegistry.cs`; expanded AppServer and subprogram chains | Complete registered-node identity is in [nodes](quicker-nodes.md); invocation caller evidence in [triggers](quicker-triggers.md); generated call/interface/runtime evidence in [subprograms](quicker-subprograms.md). |

## Verified chains and invariants

### Editor lifecycle

`ActionEditMgr.EditAction` chooses the XAction designer, looks up an existing editor for the action's location, creates an independent designer with Owner=null/Topmost=false/ShowActivated=true, then calls Show and Activate. The loaded centering helper selects a display and reaches HWND SetWindowPos in the exported placement utility. WPF/HandyControl native creation/destruction implementations are not part of these exports.

The main Save button syncs the current draft. Without Ctrl it checks whether saving is allowed, sets Result=true and follows the close helper; with Ctrl it awaits the save-without-close path. Close with no explicit Result syncs the draft and can ask Save/Do not save/Cancel; Cancel sets CancelEventArgs.Cancel, and Save marks the result true. The manager's Closed callback consumes ResultActionItem only for an accepted result and owns subsequent application-data update work. This is not evidence of an atomic disk transaction equivalent to NxTools Core.

### Step form and variables

`IStepRunner/IStepRunningInfo` -> ordered input/output definitions -> ActionStepEditorWindow -> InputParamEditorControl and appropriate parameter editor -> input/output dictionaries -> runner/helper/context. A control field can change other fields' applicability. Save collects visible inputs and visible output selectors. The step is cloned into ResultStep; its variable collection is shared with the parent editor.

`VariableSelector` offers no mapping, an existing destination or explicit creation. `XActionUiHelper.CreateVariable` opens an owned variable dialog, presets type/name and inserts an accepted definition into the shared collection. Cancelling the step does not establish rollback of that already accepted variable creation.

Expanded variable Save verifies the name and duplicate policy, can explicitly select an existing variable when allowed, copies definition flags/defaults into Result and tries conversion for applicable nonempty fixed defaults. `$=` defaults skip this fixed-value conversion branch; this is not proof of expression validity.

### Context and information

ActionType chooses implementation; ActionTrigger identifies the invocation source. ActionExecuteContext retains InputParam, ExtraData, target information, parent/root scope and cancellation. GetSysInfoStep exposes system/action fields as outputs. GetSelectedTextStep can use an explicitly enabled action-parameter source, association-provided text context or the selected-text acquisition path. Current Clipboard is a separate step.

Selected-text metadata exposes success/content/encoded content/source URL, plus an Html-only fragment output. The shared failure wrapper writes the optional error-message output. URI encoding and source-URL extraction have output-mapping guards. Source URL comes from available Clipboard metadata rather than being inferred from text.

### Execution and testing

The designer exposes run/debug and parameterized variants. The parameterized debug path opens an owned multiline input window, requires a value and invokes the common runner. RunAction synchronizes/backs up the draft, optionally minimizes the editor, then calls AppServer.ExecuteAction with ActionTrigger.ActionEditor and the chosen input parameter/debug flag. This is real execution, not a universal mock mode. HtmlActionLogger records step grouping, input origin/value and output destinations; its payload persistence must not replace NxTools' payload-free production diagnostic contract.

### Undo, versions, backup and partial execution

HistoryManager deduplicates serialized snapshots and clears redo on a new entry. Its undo/redo stacks are SizedStack(50); SizedStack.Push removes the oldest item once count exceeds capacity. This is a real50-entry stack bound, not merely a constructor hint. Snapshot history is independent of formally saved action versions. [Q16]

ActionAutoBackup derives `Personal/Quicker/_actionBackups/yyyy/MM`; idle backup is throttled at60000ms and explicit before-run/close backup uses a separate call. This is source path derivation, not inspection of user backups. History-window restore validates XAction/data, replaces Steps/Variables/SubPrograms and updates presentation/history. It is not evidence of automatic crash recovery or an accepted persistent save. `.qka` import/export is explicit action interchange, not generic package execution. [Q17]

RunSelectedSteps builds a temporary action from selected steps and cloned owner definition; normal path minimizes the parent, waits2000ms and calls ExecuteAction with empty input/ActionEditor. It does not automatically execute upstream producer steps. A lone comment containing URLs has an open-URL special path, so even selecting a comment is not universally effect-free. The main run tooltip separately documents Ctrl immediate and Shift/debug variants. [Q18/Q14]

## Migration boundary

[UX analysis and application to NxTools](../ui/quicker-workflow-ux-analysis.md) separates source facts from recommendations. Retain Rust state/typed compilation, C# native APIs and official GPUI rendering. Keep stable IDs, existing script trust, native ACK/effect truth, explicit Save/Cancel and canonical capability-plan P0–P8. Quicker's WPF classes, permissive conversions, textual expression evaluator, Clipboard-based step copying and native acquisition strategies are not automatic implementation choices for NxTools.

## Limits and verification

- No exported code or Quicker action was executed. The installed application was launched with user authorization; it reported an existing instance. Installation/configuration were not modified and AppData was not inspected. Proprietary exports/assets remain outside the repository.
- The existing target/popup runs at High integrity while the GUI controller runs at Medium. Input was rejected by UIPI; the action-editor walkthrough, keyboard/drag/focus/DPI and native cancellation acceptance remain unverified. Actual screenshot and exact evidence are in [coverage](quicker-coverage.md).
- Decompiler output includes obfuscated names/control flow and does not establish original source, rebuildability or framework native implementation. Only explicitly preserved pack URIs are recorded; reconstructed Page names do not establish original URI spelling.
- XAML dimensions describe the reference, not NxTools target dimensions or minimum-size acceptance. The inspected Save/Closed flow does not establish Core-like disk transaction guarantees.
