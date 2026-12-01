# Quicker reusable subprograms

Version/export conventions: [reference index](quicker.md). Here `N/` is `decompiled/Quicker/Quicker/`, `E/` is `expanded/Quicker/Quicker/`, and `R/` is `decompiled/Quicker/`. Export lines are lookup coordinates; tokens identify this assembly version. Findings describe the XAction system, not legacy OldSubProgram/SubProgramActionRunner.

## Definition kinds and identities

`Quicker.Domain.Actions.X.BuiltinRunners.SubProgramType` (`0x02001247`, `N/Domain/Actions/X/BuiltinRunners/SubProgramType.cs:5`) has **Internal, Global, Network**. Invocation-local variables are a separate scope, not a fourth definition kind.

| Definition | Ownership / call identity | Editing / viewing |
| --- | --- | --- |
| 动作内子程序 | Embedded in action.SubPrograms; literal name, runtime internal equality is case-sensitive | In-place body editor with main/subprogram navigation |
| 公共子程序 | DataService.GlobalSubPrograms; `%%` + ID; lookup also accepts case-insensitive name after prefix | Independent designer reused by definition ID |
| 网络共享子程序 | Shared ID/revision; `@@id@revision@title` | Read-only preview, pinned call, or imported editable internal copy |

Identifier helpers are `SubProgramHelper.GetNetSharedSpIdentifier` / `GetGlobalSubProgramIdentifier` (`0x06009DF4/0x06009DF6`, `N/Domain/Actions/X/SubPrograms/SubProgramHelper.cs:193`). Internal runtime equality is in generated predicates (`0x06009E1B/0x06009E1C`, E same file:845); global name fallback is DataService generated predicate (`0x06008FE2`, `E/Domain/Services/DataService.cs:7775`).

## Authoring and commit scopes

### Create and edit an internal definition

1. Internal list Create opens owned `Quicker.View.X.SubProgramEditWindow` for name/description.
2. Name is trimmed; accepted creation checks nonempty/duplicate and rejects `@`, `%`, comma, `$`, space, `?`, `&`. It creates GUID/time and adds the definition **before** entering its body.
3. Body editor edits a clone, with its own steps, variables and history. Save body into parent action draft, then save parent action.

Entry: `InternalSubProgramListControl.Trv6jympSlD` (`0x06007EAF`, `N/View/X/Controls/InternalSubProgramListControl.xaml.cs:122`) -> `SubProgramEditWindow.M3j6H2V04K6` (`0x06007B63`, `N/View/X/SubProgramEditWindow.xaml.cs:86`) -> `ActionDesignerWindow.EditSubProgram` (`0x06007852`). `SubProgramHelper.IsValidSubProgramName` (`0x06009DFE`, `N/Domain/Actions/X/SubPrograms/SubProgramHelper.cs:348`) owns the character rule.

`SubProgramEditor.SetSubProgram` (`0x06007A5A`, `N/View/X/SubProgramEditor.cs:250`) clones and resets draft/history. `GetResult` (`0x06007A61`, `:359`) collects variables/steps/name/description/summary and source/share fields.

Navigation is **not** independent unsaved tab drafts:

| Command | Actual effect |
| --- | --- |
| Body 保存 | `gXeVzgSPR0B` -> `QUnVzrwgVLK` (`0x0600784C/0x0600784F`): validate rename, update parent definition/references/edit time, reset/collapse body and return main. |
| Body 取消 | `SubProgramEditor_OnCancel` (`0x06007850`): confirm changed editable body and discard its clone. A newly added definition remains. |
| Select 主程序 or another subprogram | Save current body before navigation; failure blocks switch. |
| Close active subprogram tab | Save-and-return, then remove navigation tab; not Cancel. Inactive-tab close only removes navigation. |
| Save parent action / global library | Separate outer commit scopes, not implied by body Save. |

Evidence: `N/View/X/ActionDesignerWindow.xaml.cs:1678`, `:1827`; navigation `tEj6Tlh7BIb` / `EAg6TMDBpbU` (`0x0600786C/0x0600786F`, `E/View/X/ActionDesignerWindow.cs:2564`); body controls `R/View/X/Controls/subprogrameditor.xaml:681`.

### Declare the callable interface

Each variable independently marks **IsInput** and **IsOutput**. Both means caller-provided initial value plus final output; neither means local state. ParamName is presentation only, falling back to variable Key. Call interface identity is **`var:` + Key**, not ParamName or definition GUID. Renaming an interface variable warns that existing call mappings can be lost.

Evidence: `N/View/X/VariableEditorWindow.xaml:229`; `ActionVariable` (`0x020011A4`, `N/Domain/Actions/X/Storage/ActionVariable.cs:96`); `SubProgramEditor.FFE6Vykan3T` (`0x06007A6B`, `N/View/X/SubProgramEditor.cs:555`). Input settings UI saves multiline, choices/only-choose, text tools, visibility and SkipEval; output settings save visibility (`InputParamSettingsWindow.Save`, `0x06007AD6`; `OutputParamSettingsWindow.Save`, `0x06007AF2`).

`SubProgramStep.CreateStepInParam` (`0x0600A45C`, `N/Domain/Actions/X/BuiltinRunners/SubProgramStep.cs:270`) projects name/key/default/type/InternalType, multiline, visibility, SkipEval and tools. OnlyUseSelect changes editor Type to Enum/Input. It does **not** project stored IsRequired, ValidationPattern, IsAdvanced or VariableMode. Stored schema fields are not evidence of universal enforcement. `ValidateParam` (`0x0600A457`, `:114`) throws NotImplementedException.

### Insert and configure a call

Drag internal/global/shared definition to body position. Step creation uses `sys:subprogram`, opens the call form **before insertion**, and inserts only on acceptance. Global/shared insertion presets `skipDebugOutput="1"`; internal insertion retains runner default false. Sources: `StepListControl.<CreateSubProgramStep>d__24.MoveNext` (`0x06007DA3`, `E/View/X/Nodes/StepListControl.cs:5177`) and `<CreateSubProgramStepFromSharedSubProgram>d__25.MoveNext` (`0x06007DA8`, `:5340`).

An unchosen generic call first offers internal definitions; none yields “请先创建子程序”. Editing resolves the stored identity before opening an owned ActionStepEditorWindow; failed lookup rejects (`<EditStep>d__29.MoveNext`, `0x06007DB2`, same file:5679).

Generated form contains callee inputs, `isSuccess`, callee outputs and common `errMessage`; `stopIfFail` defaults true, `skipDebugOutput` false. Hidden summary is retained for display. Save collects visible controls/maps. Visibility affects authoring presentation, not removal of runtime declarations. `ActionStepEditorWindow.PfJ6H8B0nun` (`0x06007B16`, `N/View/X/ActionStepEditorWindow.cs:246`), visibility `BFV6HQZ4MIv` (`0x06007B1A`, `:917`) and Save `p5v6HIbYZ0M` (`0x06007B1F`, `:1151`).

Definition navigation is separate: `ActionDesignerWindow.OpenSubProgram` (`0x06007856`, `N/View/X/ActionDesignerWindow.xaml.cs:2113`) opens internal in-place, global independent designer or shared web page.

## Rename, extraction, copies and interchange

| Operation | Verified behavior / boundary |
| --- | --- |
| Context-menu internal rename | `RenameInternalSubProgramAsync` (`0x06007994`, `E/View/X/ActionDesignerWindow.cs:8003`) validates, warns and traverses supported literal calls through If/Else using `XActionUiHelper.ReplaceSpName` (`0x06007BC6`, N helper:1214). Case-sensitive; does not cover showText operation references. |
| Rename through body Save | Uses `SubProgramHelper.ReplaceInternalSubProgramName` / `ReplaceActionSubProgramIdentifier` (`0x06009DF9/0x06009DFA`, N helper:232): case-insensitive literal replacement plus supported `$sp$old` showText text. Different coverage from context-menu rename, not a general script rewrite. |
| Duplicate internal | Clone with accepted suffix/name/new GUID, without redirecting callers (`DuplicateInternalSubProgramAsync`, `0x06007971`, E designer:7000). |
| Delete / clear unused | Reject while body open; use supported literal/showText usage scan and confirmation. Clear-unused removes one computed batch, not a repeated dependency fixed point (`DeleteInternalSubProgram`, `0x06007854`; `ClearNotUsedInternalSubPrograms`, `0x06007855`, N designer:1980). |
| Extract selected steps | Scan read/written variable keys, clone relevant declarations with SaveState=false and inferred interface flags, move selection into definition, insert mapped call at earliest selected position. Author is explicitly asked to review interface/unused variables; not guaranteed semantics-preserving refactoring (`StepListControl.u5s6pmxuavS`, `0x06007CE0`, E list:1367). |
| List .qka import | Parse SubProgram, reject empty/mistaken action file/duplicate name, assign fresh GUID and add (`InternalSubProgramListControl.bW06jWpbQSe`, `0x06007EB1`, N list:187). |
| Body .qka import | Replaces Variables/Steps with history; keeps current identity/name/description/summary (`SubProgramEditor.M1S6VUTyO93`, `0x06007A63`, N editor:387). |
| Body export | GetResult -> indented SubProgram JSON `.qka`; default `子程序_{name}_{yyyyMMdd_HHmmss}.qka` (`XActionUiHelper.ExportSubProgram`, `0x06007BBE`, N helper:650). |
| Definition copy/paste | Custom clipboard format `quicker-subprogram-item`, not call mappings. Duplicate-name accepted rename assigns fresh GUID; no-collision exported paste jumps to Add without itself regenerating ID (`PasteSubProgramAsync`, `0x0600798F`, E designer:7861). |

### Global and shared definitions

Global Create/Edit routes through `ActionEditMgr.CreateOrEditGlobalSubProgram` (`0x06008A93`, `N/Domain/Services/ActionEditMgr.cs:834`). Existing wrapper ID reuses designer; new designer is independent Owner=null/Show/Activate. Wrapper conversion is `SubProgramHelper.CreateWrapperAction` / `GetGlobalSubProgramFromWrapperAction` (`0x06009DEE/0x06009DEF`, N helper:26); accepted Closed writes DataService (`E/Domain/Services/ActionEditMgr.cs:3931`, `:4033`). Save-without-close has a global branch. Global rename keeps ID; duplicate names require confirmation.

- **Internal -> global:** confirm, clone, resolve name/ID collision, write global, remove internal and rewrite calls (`ConvertToGlobalSubProgram`, `0x06007853`, N designer:1888). Actual conversion predicate is narrower than its warning: its dependency conjunct requires own SubPrograms.HasData and missing called name (`0x06009E21`, E helper:894); a null/empty own collection does not satisfy that test.
- **Global -> internal conversion:** backup warning, clone/new GUID, resolve name, add internal and rewrite supported calls; global original remains (`ConvertGlobalSpToLocalSpAsync`, `0x06007962`, E designer:6457).
- **Create internal copy:** clone/new GUID/time, `(动作内副本)` suffix, clear share IDs, add; no caller rewrite (`CopyGlobalSubProgramToInternal`, `0x06007864`, N designer:2290).
- **Shared browsing:** query/Enter, space-prefixed favorites, empty Enter for favorites; preview/import/highlight are separate commands (`SharedSubProgramListControl`, N XAML:35; query `0x06007F11`, E control:540).
- **Shared preview:** `AppHelper.PreviewSharedSubProgram` (`0x06004252`, N utility:2622) fetches revision **0**, creates read-only designer through generated callback `0x060042C5` (E utility:5028). It does not necessarily preview a pinned call revision.
- **Pinned call:** drag stores `@@id@Revision@Title`. List import requests id/null revision (`ImportSharedSubProgramAsync`, `0x06007976`, E designer:7162); converting an existing network call explicitly fetches its pinned version (`ConvertNetworkSharedSubprogramToInternalSp`, `0x06007967`, E designer:6633).
- **Publishing:** owned ShareSubProgramWindow validates name/description and update changelog, builds XSubProgram payload with embedded global dependencies (`ShareSubProgram`, `0x0600660B`, E window:1251). Successful response updates source share identity/time (`ActionEditMgr.ShareSubProgram`, `0x06008A94`, N manager:905).

`ShareActionHelper.EmbedGlobalSubPrograms` (`0x06006AB5`, `E/View/Share/ShareActionHelper.cs:23`) scans enabled supported calls/showText references, clones global dependencies and rewrites to internal names. Missing dependencies throw; expansion has a10-pass bound. That publishing conversion bound is **not** runtime recursion depth.

## Runtime data flow and scope

```text
XActionRunner.RunChildSteps -> registered runner.Execute
 -> SubProgramStep.Execute -> XActionHelper.ExecuteCommonAction
 -> resolve stored identity in caller context
 -> resolve internal/global/shared definition
 -> create child ActionExecuteContext with inherited target/action/debug/id/token
 -> initialize all callee declarations and quicker_in_param
 -> run callee steps
 -> check ReturnError -> map declared outputs -> interpret stop flag
 -> finally clear caller.ChildContext and dispose child
 -> common wrapper writes success/error and applies failure policy
```

| Anchor | Token | Export location |
| --- | --- | --- |
| XActionRunner.RunChildSteps / dispatch | `0x0600B2DD/0x0600B2E0` | `N/Domain/Actions/Runner/XActionRunner.cs:453`, `:498` |
| SubProgramStep.Execute / generated worker | `0x0600A45A/0x0600A46D` | N runner:254; E runner:725 |
| GetSubProgram / identifier lookup | `0x0600A458/0x06009DF1` | N runner:120; E helper:108 |
| Declaration initializer | `0x0600A459` | N runner:144 |
| Common action wrapper / input resolver | `0x06009D73/0x06009D9A` | N XActionHelper:1104; E helper:2277 |
| Default conversion | `0x06009DD4` | `N/Domain/Actions/X/Variables/VariableHelper.cs:123` |

Internal lookup checks current definitions then parent/root fallback; **definition lookup is not variable inheritance**. The exported identifier lookup has an outer nonnull actionSubPrograms gate even around global/network paths; parent/root fallback may provide the collection. Shared lookup checks memory id@version, action/SQL cache, then remote with revision (`DataService.GetSharedSubProgram`, `0x06008E62`, N service:140; `<GetSharedActionAsync>d__109`, `0x06009030`, E service:9318). Calls are neither always-network nor guaranteed-offline.

Child CustomData is fresh. GetVarValue reads only current dictionary and throws if missing; SetVarValueWithoutConvert writes current dictionary/rejects readonly (`ActionExecuteContext`, `0x06009BFD/0x06009BFB`, N context:380). Public StepContext exposes explicit GetRootContext/GetParentContext (`0x06002E72/0x06002E73`, N/Public/StepContext.cs:58), not an ordinary lexical variable picker.

| Declaration / mapping | Initialization |
| --- | --- |
| Non-table input with `var:key` entry | Resolve value in **caller** context, convert, store in child. Present empty is not absence. |
| Non-table input without entry | Callee DefaultValue through ConvertToType. |
| Non-input local | ConvertVarDefaultValue; Text remains stored text, number/bool convert, empty list/dict create collections, dates have their own current/offset/conversion handling. |
| Table | New table/schema initially; mapped DataTable is reused, not cloned; nonnull wrong type fails. Missing mapping/local may use default table text. |

Mapped `$=`/`$$` evaluation belongs to caller input resolution unless SkipEval; evaluation of caller string-variable prefixes additionally depends on EnableEvaluateVariable. Defaults are not uniformly eager expressions. Initialization failure names the variable and skips body execution.

Every IsOutput declaration is read after ReturnError check and passed to caller OutputResult. Unmapped outputs have no destination. Dictionary-member assignment/conversion follows caller definitions. SaveState persistence branches require root context; a child-local SaveState flag alone does not prove persistence (`N/Domain/Actions/X/XActionHelper.cs:870`).

## Termination, output ordering and failure

`StopActionStep.Execute` (`0x0600A2B5`, N runner:157) supports normal return versus force-stop-whole-action. ReturnResultObject/text is separate from declared subprogram outputs; the call node has no implicit scalar return port.

| Termination | Output mapping / caller outcome |
| --- | --- |
| End / normal StopFromCode without ReturnError | Maps outputs; successful return. |
| ReturnError=true | Rejects before output loop; uses ReturnResult as error message. |
| Initialization failure or exception escaping RunChildSteps | No normal output loop; failure. |
| Ordinary loop exception caught by RunChildSteps | Loop sets OperationFailed; subsequent output loop can still run before stop-flag handling. |
| Other child stop flag | Outputs may already be mapped; failure preserves child reason. |
| ForceStop | If reached, output loop precedes flag handling; explicitly force-stops caller. `stopIfFail=false` cannot undo that. |

Common wrapper writes requested isSuccess/errMessage before stop policy. With stopIfFail=false it records ignored failure; otherwise propagates failure reason. UserCancel/ForceStop/nested calls suppress extra top-level warning. Child token is inherited and ChildContext cleared in finally. Step-loop stop checks occur **after** step execution; delay uses Thread.Sleep. No universal deadline, cancellation poll or immediate interruption of arbitrary native/script work is established.

No runtime depth/cycle counter or recursion prohibition appears in the studied lookup/call/child-step chain. Parent definition lookup permits resolving self/sibling names. A CLR stack limit is not a product-enforced recursion policy.

## Script/API invocation is a different contract

`Quicker.Public.StepContext.RunSp/RunSpAsync` (N/Public/StepContext.cs:100) forwards to `ActionExecuteContext.RunSp` / RunSpAsync (`0x06009C33/0x06009C34`, N context:925). `RunStandaloneSubprogram` (`0x06009E00`; generated MoveNext `0x06009E2A`, E helper:983) resolves the same definition but uses a standalone worker (`0x06009E16`, E helper:681). Scheduling primitive `jCJb9REbPXXHmvEwYR0j.ULSEAIEbZL3vH42YwnmH.LkyEbFihKk3` (`0x06004607`, R namespace/type.cs:79) starts background Thread/TaskCompletionSource without explicit STA.

- Inputs are dictionary entries by **unprefixed Key**, not ActionStepParam/`var:key`; only IsInput consumes them. There is no call-form expression evaluation of supplied objects.
- Result dictionary contains unprefixed IsOutput keys, not node success/error ports or stopIfFail.
- Child definition collection comes from caller.XProgram.SubPrograms, unlike node runner's callee.SubPrograms.
- Worker gathers outputs before flags; throwIfFail controls rethrow, skipUserCancel can suppress UserCancel flag exception. With throwIfFail=false a failure may return empty/partial results. Missing definition throws outside that worker catch.
- Parent/root explicit access and mutable table reuse remain; fresh local dictionary is not a deep-copy guarantee.

## Resource identities and limits

Preserved URIs include `view/x/controls/subprogrameditor.xaml`, `internalsubprogramlistcontrol.xaml`, `globalsubprogramlistcontrol.xaml`, `sharedsubprogramlistcontrol.xaml`, `view/x/subprogrameditwindow.xaml`, `inputparamsettingswindow.xaml`, `outputparamsettingswindow.xaml` and `view/share/sharesubprogramwindow.xaml`, all under `/Quicker;component/`. InitializeComponent anchors are SubProgramEditor `0x06007A8B`, N editor:1151; E internal/global/shared controls:550/474/169; E input/output settings:143/97; E ShareSubProgramWindow:302.

This is static managed/XAML evidence. File/account gates were observed without deriving entitlement tiers. No universal requiredness/regex enforcement, complete dynamic-call rewrite/usage analysis, runtime recursion safety or side-effect-free subprogram tester is claimed. Live acceptance is recorded in [coverage](quicker-coverage.md).
