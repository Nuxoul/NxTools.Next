# Quicker invocation, context and result contracts

Version and export conventions are defined in [the reference index](quicker.md). `E/` means `expanded/Quicker/`, `D/` means `decompiled/`; paths and line numbers locate exported text, not original source. Examples are synthetic. This reference describes Quicker, not implemented NxTools capabilities.

[Event field producers and provider lifecycle](quicker-events.md) cover all15registered groups/28event keys. [Mouse, floating, HTTP and companion entry boundaries](quicker-secondary-entries.md) extend the main entry matrix with accepted configuration, surface/native show-hide and request/response/IPC completion.

## Shared execution boundary

Implementation (`ActionType`), invocation (`ActionTrigger`), supplied context and user variables are separate layers. Text/image/file associations describe eligibility and acquisition behavior; they are not additional ActionType implementations.

| Boundary | Exact identity | Evidence / responsibility |
| --- | --- | --- |
| Root execution | `Quicker.Domain.AppServer.ExecuteAction`, `0x060087AA` | `E/Quicker/Domain/AppServer.cs:383`: resolves action links and launches a worker. Only `isWaitComplete` waits and returns context; asynchronous null is not completion. |
| ID/name dispatch | `ExecuteActionByIdOrName`, `0x060087AB` | Same file:493; resolves exact lookup and URL-decoded fallback, then forwards execution. |
| Worker | `AppServer.<>c__DisplayClass29_0.zWnl2fDA3h9`, `0x060087EE` | Same file:1613; creates/registers root, runs ActionTypeManager, removes running context, invokes completion callback and disposes. |
| Context constructors | `Quicker.Domain.Actions.ActionExecuteContext`, `0x06009BCB/0x06009BCC` | `E/Quicker/Domain/Actions/ActionExecuteContext.cs:212`; target, parent/root, input, token and identity. |
| Shared extra data | `ActionExecuteContext.ExtraData`, `0x06009C31` | Same file:1355; a child reads root ExtraData, not an independent per-step dictionary. |
| Stop | `ActionExecuteContext.StopAction`, `0x06009C01` | Same file:789; ForceStop cancels owned CTS, propagates to ChildContext, sets flag and closes wait windows. |
| Extra-data schema | `Quicker.Public.Entities.ActionExtraContextData`, `0x02000078` | `D/Quicker.Public/Quicker/Public/Entities/ActionExtraContextData.cs:9`; possible Text, Files, CaptureImage/Area, HttpRequestEventArgs, browser click/connection and pre-search HWND. Presence in the schema does not mean populated for every origin. |

Root initialization normalizes null InputParam to empty, sets trigger/IsRootContext, creates an owned CTS and records foreground HWND (`AppServer.cs:1663`). With null target, ordinary origins obtain GetPointTargetInfo; SearchInput/SearchCallback/SearchContextMenu instead get a new PointTargetInfo (`:1646`). The saved pre-search HWND is separate from target-under-pointer and current foreground.

The incoming nullable cancellation token is accepted/forwarded by public dispatch, but the studied ExecuteAction body does not capture it into the worker. The worker creates a fresh CTS. A search query token can suppress stale results without proving cancellation of a generator already executing effects. `Task.Run(token)` alone does not interrupt a started body.

## Entry / supplied-data / result matrix

“Empty” means explicitly empty; “none” means this caller does not populate extra data.

| Activation | ActionTrigger | InputParam | Supplied ExtraData | Result / effect boundary |
| --- | --- | --- | --- | --- |
| Panel button | Panel, or passed key origin | Empty | None | Button activation starts action; opening panel does not. |
| Registered action hotkey | Hotkey | Configured ActionParam | None | Process/blacklist/enabled gates and optional key-up wait precede dispatch. |
| Ordinary action-search activation | SearchWindow | Empty | Text=empty; saved pre-search HWND | Discovery builds candidates; only selected-result processing executes. |
| Selected-action realtime search | SearchInput | `search:` + query | Saved pre-search HWND | Real action execution computes candidates and returns ReturnResultObject/ReturnResult. |
| Selected-action execution without item | SearchWindow | Raw typed text | Text=typed text; saved HWND | Executes after selection, not a callback candidate. |
| Candidate Operation=callback | SearchCallback | Candidate Data | Saved HWND | Reinvokes generator on activation; not supplied the entire candidate/query model. |
| Candidate menu leaf | SearchContextMenu | `menu:<menuData>:<candidateData>` | Saved HWND | Click handler executes; menu construction does not. |
| Browser context menu | BrowserContextMenu | Configured template with `%s` replaced by SelectionText | Incoming BrowserMenuClickData and connection | Does not synthesize Text/Files/CaptureImage. |
| Webpage action button | WebpageButton | Empty | BrowserConnectionInfo | Separate message from context-menu click. |
| Event task | EventTrigger | Literal, `$=` result or `$$` interpolation | None | Event dictionary serves filtering/templates; only rendered parameter reaches action. |
| URI / IPC runaction/debugaction | Extern | Parsed action parameter | None | Waits and replies ReturnResult or OK/error. |
| WebSocket / push ACTION | Extern | Message Data | None | Wait/WaitResponse controls waiting; acceptance is not completion. |
| Text association menu | Association | Source text | Text=source text | Executes on click; no universal source replacement with ReturnResult. |
| File association menu | Association | Empty | Files=list | File acquisition can consume supplied files once. |
| Image association menu | Association | Empty | CaptureImage and source CaptureArea | First eligible capture may consume supplied bitmap. |
| TextWindow custom subprogram processor | Inherited parent/root | Inherited InputParam, not processing text | Inherited root data | Named Input/Params/TextWindow and Output/Operation form a separate return contract. |

## Configuration to actual caller

### Panel and hotkeys

`Quicker.View.PopupWindow.ExecuteButton` (`0x060062B7`, `E/Quicker/View/PopupWindow.cs:646`) resolves button/action/target, handles Folder/GoParent/OpenProfile separately and requests hiding for ordinary actions unless DoNotClosePanel. Generated callback publishes NotifyButtonClick (`:5262`). AppServer subscribes at `:90`; handler `lHq6ftSmoQE` (`0x060087A2`, `AppServer.cs:218`) reaches ExecuteAction with empty input/null extra. Pinned/unpinned target handling is distinct. Scroll-on-button uses ScrollOnButton plus a scroll action parameter (`PopupWindow.cs:198`).

Hotkey configuration is `Quicker.View.Hotkeys.ActionHotkeyEditorWindow.NoyVr0Ie4Y8` (`0x060072D7`, `E/Quicker/View/Hotkeys/ActionHotkeyEditorWindow.cs:143`): accepted ActionId, Keys, BindingProcessName, BlackList, WaitKeyUp and ActionParam. Settings saves accepted add/edit results in `Quicker.Settings.Pages.Triggers.ActionHotkeysSettingPage` (`:89`). Runtime `HYtf3i6S2bwcy9RqdL9B.WFTtTb6S0jWkMbjvwHvW` registers native hotkeys (`:372`), checks predicates (`:191`) and dispatches Hotkey/ActionParam (`:1304`, `:1384`), after optional WaitKeyUp (`:1377`).

`Quicker.Domain.Messages.HubExtension.NotifyRunAction` (`E/Quicker/Domain/Messages/HubExtension.cs:73`) feeds AppServer.RunActionMessage. Handler `Uax6fsue63V` (`0x0600879E`, `AppServer.cs:130`) prefers explicit Param, otherwise parses embedded text. `TryExtractActionAndParam` (`0x0600879F`, `:187`) preserves an exact existing action name even if it contains spaces/question marks.

`Quicker.Domain.QuickActions.QuickActionRunner` provides a separate common adapter: action/parameter extraction (`:232`), input replacement `%%` (`:262`), regex groups (`:292`) and NotifyRunAction (`:324`). `{cliptext}`/`{selection}` explicitly acquire data (`:372`); they are not universal trigger attachments.

### Search: discover, generate, activate

The association control saves EnableRealtimeSearch/SearchBoxPlaceholder (`Quicker.View.X.Controls.ActionAssociationControl.SaveActionAssociations`, `0x06007E41`, `E/Quicker/View/X/Controls/ActionAssociationControl.cs:108`). XAML `D/Quicker/Quicker/View/X/Controls/ActionAssociationControl.xaml:167` describes repeated calls after selecting an action.

Ordinary `Quicker.Domain.Searching.Actions.QuickerActionSearchPlugin.DoSearch` (`0x0600898B`, `E/Quicker/Domain/Searching/Actions/QuickerActionSearchPlugin.cs:273`) builds candidate models without running each action. `ProcessResult` (`0x0600898A`, `:206`) executes selected action with empty input and saved HWND; query text is not automatically copied into action input.

Selected-action provider `YvfTdjEHnkcCHaydUTIi.Ci380XEHYrFI5jUu8Bac` (`0x02000652`, E-relative namespace/type path):

- `yNdpENo4ttW` (`0x060035CA`, `:56`) requires selected action and enabled realtime association.
- Generated `ruZHnbL0n9U` (`0x060035E2`, `:966`) calls ExecuteAction(wait=true, SearchInput, `search:` + input). CustomSearchResult object, JSON or operation-item text become candidates; cancellation prevents applying stale results.
- `U7XpEu8TwgK` (`0x060035CD`, `:140`) handles activation. No selected result invokes a delayed worker with raw typed input/Text (`:1187`).
- `LMkEH2nGgE2` (`0x060035CF`, `:198`) applies candidate operations only on activation: run, text, paste, input/inputtext, copy, sendkeys, or callback. Callback reinvokes selected action with candidate Data (`:310`).
- Menu callback `g9QHnFmSPcD` (`0x060035DD`, `:904`) uses SearchContextMenu and the composed menu parameter. Parents/separators receive no execution handler.

`Quicker.View.SearchWindow` cancels/replaces queries and increments serial (`E/Quicker/View/SearchWindow.cs:685`); debounce (`:727`) is normally20ms, selected-action100ms, with some shortening200ms. `SetResults` serial guard is at `:782`. Hiding cancels the query and schedules hiding (`:666`), not a guaranteed termination of already-running action effects.

### Browser integration

`BrowserContextMenuBindingWindow` preserves `/Quicker;component/view/x/controls/browsercontextmenubindingwindow.xaml`. Form fields are contexts, document/target URL patterns and action parameter (`D/Quicker/Quicker/View/X/Controls/BrowserContextMenuBindingWindow.xaml:59`). Save requires contexts; Cancel rejects; Clear accepts null binding (`E/Quicker/View/X/Controls/BrowserContextMenuBindingWindow.cs:95`). Parent copies accepted ResultBinding only (`ActionAssociationControl.cs:357`).

Runtime `Eb6wgG63eWeHjITSZbjh.PspiZi63Fakca0qFQw9W` exports menu entries only when globally enabled and binding has nonempty DocumentUrlPatterns (`:1154`, `:1852`). Click handler `z2463OB8MQd` (`0x0600946A`, `:335`) deserializes BrowserMenuClickData, resolves MenuItemId, substitutes `%s` and dispatches BrowserContextMenu. Webpage handler `FPJ63RlsoNF` (`0x06009468`, `:302`, execution `:1988`) passes connection only.

`Quicker.Public.Entities.BrowserMenuClickData` (`0x0200007A`) contains Info/Tab/BrowserInfo. Info includes SelectionText, PageUrl, LinkUrl, SrcUrl, FrameUrl/Id, Editable, MediaType and menu IDs. These are incoming optional browser fields. Image SrcUrl does not imply downloaded bitmap/file context. Browser-side JavaScript and per-context population were not inspected.

### Event tasks

Editor resource `/Quicker;component/settings/pages/triggers/events/eventtriggertaskeditorwindow.xaml` is preserved by `Quicker.Settings.Pages.Basic.AutoTriggers.EventTriggerTaskEditorWindow`. Save (`E/Quicker/Settings/Pages/Basic/AutoTriggers/EventTriggerTaskEditorWindow.cs:184`) captures EventType, Params, ActionIdOrName, enabled/machine restrictions, ActionParam, filter, throttle/delay and SkipFurtherTasks. Provider-generated available-variable labels are not ordinary action-variable initialization.

Registry `MVZbYSndFPuOi0Tlhka.xCFOEvn9YcQkCoquckj` (`0x02000599`, `:47`) registers15provider groups. Network/Bluetooth registration is Win10+. Reset/start admits enabled, supported tasks for the valid machine with a nonempty action (`:103`). Stop stops providers (`:158`).

Shared runtime `t2j6FJvMuj7aOHmTtHh.NAqQGdvp9q3i8pJPsfc` (`0x0200059E`) checks global active/pause and filter (`:159`); filters require `$=` (`:191`). `<DoTriggerAction>d__25.MoveNext` (`:516`) renders ActionParam from eventDataDict, throttles by **task ID plus rendered parameter**, delays with Task.Delay without a supplied cancellation token, then invokes EventTrigger with null extra/token (`:641`). SkipFurtherTasks controls the provider matching loop, not action ReturnResult. Provider Stop does not establish cancellation of queued delayed actions.

| Provider full type, relative to E/ | Event keys / constructor line |
| --- | --- |
| `UjOj292hnVUPe5XsmJJ.DBFo6B2l1YZOtnYDsFv` | WindowActivated, WindowDeactivated;83 |
| `GYCCbm0lDhGYePQ1v8C.YJxCyO0HXS22FdO4IJ0` | ProcessStarted, ProcessExited;305 |
| `acit6b1v6XgeSsDG8Jg.pWPidO1nM0CkEcM6woQ` | NetworkConnected, NetworkDisconnected;61 |
| `FDxiHgvKD0niUqtDHOC.XFI7HcvPf3Zj19GC6BC` | BluetoothDeviceConnected, BluetoothDeviceDisconnected;57 |
| `gUFldgvSr3kbLoECtqc.br5o3CvDSPIxL80TnTu` | BluetoothDeviceInRange, BluetoothDeviceOutOfRange;60 |
| `OVYM9R1ZF193odFxBwT.R7JO9l1oJ2hZwojCPFj` | DriveInserted;54 |
| `kvhY8qn22HjU4sZcgS6.EWfl5un0cFSPWrE0CuR` | AudioDeviceActive, AudioDeviceUnplugged;46 |
| `t4Up1K1dVVe636vJImJ.jxHefR19SZpfTIyNZxg` | KeyToggled;88 |
| `GL5iMLvvCBjHW3seaRv.h9Y9CcvnVMdhksqxry6` | BrowserUrlChanged;52 |
| `AHWluK1Fl6LY9vZUc7C.KPnMJs17oZToGehTgAs` | FileSystemChange;161 |
| `qRIymN16nf9XU2BG8u3.ytn9PJ1VTQeRNyCKKtW` | ClipboardChanged;99 |
| `MBlHfa0PHC3VXIyOo5S.bMffnY0ZMq5jHwmxTVp` | DisplaySettingsChanged, PowerModeChanged, SessionEnding, SessionSwitch, SessionLock, SessionUnlock, UserPreferenceChanged;42 |
| `XhlRme09tfBDj2cii3s.kbdJjp0g02KGPR1cFEU` | Repeat;50 |
| `F54cFK0mlr8YIG6llpj.VLR4KL0WWh5GDYqhnOX` | IdleTimeExpire, IdleEnd;142 |
| `gADfaK0DHLAIZOWPXTJ.kW4YGv0OTTBcKflkHYe` | BusyTimeExpire;92 |

Each type is located at `namespace/type.cs`. The complete [event-schema reference](quicker-events.md) records actual dictionary keys/types, lazy/null data, configuration defaults, subscribe/stop behavior and label mismatches for all15groups. Event dictionaries serve templates/filters, not the action's variable list. Clipboard content is read after debounce; all content-kind branches supply only cliptext. Window data comes from event records; active task/clock/device queries have their own timing.

### External calls

`Quicker.Domain.Extensions.ActionExt` emits `quicker:runaction:<id>` (`E/Quicker/Domain/Extensions/ActionExt.cs:29`). `Quicker.Domain.Services.IpcServer` (`0x02000FCD`) registers runaction/debugaction and QuickerIPCChannel (`:113`, `:140`, `:157`). `Vd06UbVwDhT` (`0x06008D6B`, `:390`) normalizes prefixes; `CgF6UwSEQAe` (`0x06008D63`, `:51`) parses ID/parameter, invokes wait=true/Extern/null extra and replies ReturnResult or OK, with distinct lookup/no-context/exception paths. External-launch capability gates are visible; entitlement internals are not part of this reference.

Common dispatcher `e4duyG6XR7U7uSQOqYIm.YEDaHp6X4HewtaA7OUMC.ECB6XbjoPe4` (`0x06009562`, `:22`) handles ACTION using message Data/Action/wait and consumes ReturnResult/ReturnError. Actual callers include PushClient (`E/Quicker/Domain/Push/PushClient.cs:521`) and WebSocket runtime `xLAQEW64Id5aItNyOA5p.MbYv0d64KSLZlOfaqxnM` (`:289`). Extern may also originate inside a local operation-item surface; it does not mean network or rich context.

HTTP server is a distinct **subprogram** caller. `kBXMFIEtZEXlOeOqCDkt.EGdRM2EtowprJ9RILDQX` (`:322`) builds Path/QueryString/QueryDict/Method, optional Body/Form/Files and calls ExecuteActionSubProgram with HttpRequestEventArgs (`:405`). AppServer (`:560`, `:599`) initializes empty InputParam/NA trigger; this is not generic runaction.

## Associations: discovery is not execution

`ActionAssociationControl.SaveActionAssociations` stores text/image/file flags, limits, regex/extensions and getter substitution options (`:103`). Matching actions are prepared by DataService; click handlers execute them.

| Family | Eligibility / real click caller | Consumption |
| --- | --- | --- |
| Text | `DataService.LEF6bU0wtkA` / `cb16b4EkZS2`, `0x06008EA4/0x06008EA5`, `:1462`; length and regex, invalid regex rejects. `ContentContextMenuService.BuildTextContextMenus`, `0x06009ABC`, `:428`; click `bC8hNWdNFWh`, `0x06009B50`, `:2834` passes source into both InputParam and ExtraData.Text. | GetSelectedTextStep uses enabled InputParam, or UnicodeText association context when both processor/substitution flags are enabled; otherwise acquires real selection. No automatic ReturnResult replacement. |
| Files | `DataService.W8C6bFWRZq9` / `DTd6be0YQJS`, `0x06008EA2/0x06008EA3`, `:1386`; count/extensions and All/Any. Menu click `jCyhtvT2ZjR`, `0x06009B08`, ContentContextMenuService`:1654`, passes empty input/Files. | `File.GetSelectedFilesStep.Wo7HearJ3wm`, `0x0600B032`, `:207`; processor + nonempty files path clears ExtraData.Files after consumption (`:278`). Later acquisition can read actual selection/Clipboard. |
| Images | `DataService.prj6b7Ix7hC`, `0x06008EA1`, `:1362`; menu click `IeghNPU0tQP`, `0x06009B36`, ContentContextMenuService`:2524`, obtains bitmap at click and supplies image/area. | `Images.CaptureStep:879`; processor + first-capture option + image + not-yet-used flag consumes supplied image once. Otherwise actual capture; cancellation remains a failure state. |

Text sources include TextWindow/CodeEditor selection, search candidate Data and current Clipboard. File sources include current Clipboard file-drop and Everything results. Image sources include viewer, screenshot and Clipboard; Clipboard's Rectangle.Empty is not meaningful capture bounds.

`GetSysInfoStep` textParam is ExtraData.Text, **not InputParam** (`E/Quicker/Domain/Actions/X/BuiltinRunners/GetSysInfoStep.cs:865`). imageParam reads CaptureImage and marks root image parameter used (`:923`), affecting first-capture substitution. Action trigger output reads the root origin. Optional output guards mean unrequested data need not be produced.

## TextWindow processors and return channels

TextWindow custom processing does not universally re-enter root ExecuteAction. `Quicker.View.TextWindow.CallSubProgramAsync` finds a named definition, creates/links a child with inherited token, initializes named Input/Params/TextWindow variables, runs child steps, reads Output/Operation and clears ChildContext in finally (`E/Quicker/View/TextWindow.cs:2442`, `:2687`). InputParam remains inherited; the processing text is a separate Input variable.

ResultOperation application (`TextWindow.cs:2139`) supports None, ReplaceAll, ReplaceSelection, Copy, InsertAfter, Append and CaretTo. This explicit return-to-surface contract differs from arbitrary text-association action execution.

`StopActionStep.Execute` (`E/Quicker/Domain/Actions/X/BuiltinRunners/StopActionStep.cs:161`) sets ReturnResultObject/text and optional root propagation. Search generators consume those channels; synchronous IPC consumes ReturnResult. Per-step output-variable mappings are not automatically entry-level results. Subprogram node/API return contracts are detailed in [the subprogram reference](quicker-subprograms.md).

## Limits

Static callers establish supplied-data semantics, not native keyboard/focus/DPI or browser acceptance. Browser incoming models were read on the desktop side only; browser-side population remains unverified. Event producer evidence is in [events](quicker-events.md); mouse/floating/HTTP/companion chains are in [secondary entries](quicker-secondary-entries.md). OtherMouse producer and installer/OS protocol registration remain unestablished. The [coverage record](quicker-coverage.md) states the live walkthrough boundary. No Quicker actions were executed during this study.
