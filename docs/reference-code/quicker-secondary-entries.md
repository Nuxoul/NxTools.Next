# Quicker mouse, floating and server entry boundaries

Version/export conventions: [reference index](quicker.md); primary entry/context semantics: [invocation contracts](quicker-triggers.md). `E/` is `expanded/Quicker/`; all coordinates below use E unless stated. For obfuscated full types, file location is `namespace/type.cs`.

| Alias | Full type |
| --- | --- |
| M | `ctnjC6EydvdOXUwT5VNa.vJRKRhEy9gTYxcmgMxxG` |
| L | `GuL4ib6ijselHuhPw8gC.mG2owb6iMWn5enrqo9o0` |
| H | `VIQE1ZVE1GKtEi1bEcnc.HkDVWoVEv9wnpKHThxcg` |
| S | `kBXMFIEtZEXlOeOqCDkt.EGdRM2EtowprJ9RILDQX` |

## Entry and payload matrix

`Quicker.Domain.Actions.Runtime.ActionTrigger` (`0x02001179`, `E/Quicker/Domain/Actions/Runtime/ActionTrigger.cs:6`) defines identities, not their input contracts. The actual dashboard name is DashboardWindow.

| Origin | Real caller / token / exported location | Input / extra / completion |
| --- | --- | --- |
| Gesture | `Quicker.View.Main.GestureWindow.VXcV0xNhW6N`, `0x0600775F`, `Quicker/View/Main/GestureWindow.cs:344` | QuickActionRunner Gesture, empty input/captured target; keyboard variants can supply key name. No rich extra/result callback. |
| CircleMenu | `Quicker.View.CircleMenu.CircleMenuWindow.CxwVvxjGcWv`, `0x06007620`, `Quicker/View/CircleMenu/CircleMenuWindow.cs:259` | Temp quick action or ID message, CircleMenu, captured target, empty explicit input. Configured quick action can encode its own parameter. |
| OtherMouse | Enum field `0x04005E8D`, ActionTrigger.cs:29 | No named or numeric live producer found. Not a synonym for AdvancedMouseAction. |
| LeftButtonPlus | L generated `Ku8hjjZGsOy` / `k1uhjCWWcml`, `0x06009101/0x06009106`, `:415`, `:491` | QuickActionRunner LeftButtonPlus, empty input/null target; configured Data supplies operation/parameter. |
| AdvancedMouseAction | M generated `YD5ls7eYRpT`, `0x06004ADB`, `:6790` | QuickActionRunner AdvancedMouseAction, empty input/**null target**, configured delay, inNewThread=false. Earlier captured target is not forwarded. |
| QuickScreenShot | `Quicker.Utilities.QuickScreenShot.CaptureAreaAndShow`, `0x06004585`, `Quicker/Utilities/QuickScreenShot.cs:140` | Empty input, explicit CaptureImage/Area, async; no result consumer. |
| FloatButton | `Quicker.View.FloatButtonWindow.TheButton_OnPreviewMouseUp`, `0x06006246`, `Quicker/View/FloatButtonWindow.cs:550` | NotifyRunAction FloatButton, empty parameter/null target, optional right-Shift debug. |
| FloatPanel | `Quicker.View.FloatPanelWindow.vekVIIHIE6Y`, `0x06006277`, `Quicker/View/FloatPanelWindow.cs:303` | FloatPanel, empty parameter/null target; TextFloatPanel uses same identity, not selected text payload. |
| DashboardWindow | `Quicker.View.DashboardWindow.eZoVKev3A2G`, `0x06006227`, `Quicker/View/DashboardWindow.cs:299` | Existing action, empty parameter/captured target, then closes dashboard. |
| HTTP route | S.MqDEtwo6Cvu, `0x06003C41`, `:290` | ExecuteActionSubProgram with named request dictionary/HttpRequestEventArgs; empty root InputParam, **NA**, synchronous named outputs. |

QuickActionType may mean keystroke/paste/open/QuickerOperation, not necessarily a Quicker action. Only QuickerAction reaches the action message boundary (`Quicker.Domain.QuickActions.QuickActionRunner.zNa6X7Wfhdd`, `0x06009547`, `Quicker/Domain/QuickActions/QuickActionRunner.cs:204`). RunQuickActionAsync (`0x06009546`, `:136`) dispatches work, not a ReturnResult completion promise; configured delay uses sleep with no token (`:472`). Gesture/floating identities do not automatically acquire Clipboard/selection/file/image snapshots.

## Standalone-tool extraction evidence

[Other Tools opportunities](../ui/quicker-other-tools-opportunities.md) compares these callers with actual Next/legacy capabilities. `Quicker.Domain.QuickActions.QuickActionRunner.zNa6X7Wfhdd` (`0x06009547`, normal `Quicker/Domain/QuickActions/QuickActionRunner.cs:202`) dispatches simple keys/open/text/built-in operations separately from QuickerAction; gestures therefore need not require a workflow. `Quicker.View.TextCommands.QuickOperationItem` normal source:216–265 declares close/tab/minimize/restore/alpha/topmost operations; expanded callbacks:703–754 reach WindowHelper or InputSimulator, including `RjBlvjbDTXY` (`0x06008079`) topmost readback/success/failure. M movement threshold is at expanded:3201; optional unknown-gesture replay/path capture at:2865, and release/End at:5430. These are static boundaries, not complete right-drag/replay or native acceptance.

## Shared mouse configuration and dispatcher

Per-executable controls persist through `Quicker.View.ProfileManagement.ExeSettingsWindow` handlers for CircleMenu/Gesture/LeftButtonPlus/MouseActions (`0x06006C67/68/6A/6B`, `Quicker/View/ProfileManagement/ExeSettingsWindow.cs:183`): SaveExeSettings then NotifyCommonDataUpdated(user_mouseActions). Standalone management pages also save selected ExeSettings (`GesturesManagePage`, `0x060024D1`; `CircleMenuManagePage`, `0x060024AE`, both settings-page files:48). Empty management-shell SaveDataFromUi is not the persistence boundary.

M builds ordered runtime rules from global and current ExeSettings.MouseActions (`:1435`), with enabled rules, DisableAdvancedMouseTriggers and visible edition limits. `lFnEiZ2DHkE` (`0x06004A39`, `:1496`) adds built-in CircleMenu/Gesture/screenshot operations. Modifier/button (`0x06004A65`, `:4811`), process (`0x06004A67`, `:4926`) and target/location/fullscreen (`0x06004A68`, `:4960`) gates precede execution.

Dispatcher `l7PEi5ORIne` (`0x06004A56`, `:3886`) records mouse usage, selects captured/current target, optionally activates pointing window and queues generated `VbGlsc1I17S` (`0x06004AD8`, `:6675`). Switch branches ShowPanel/ShowCircleMenu/DrawGestures/QuickAction/ScreenCapture. QuickAction can be dropped if operation queue already has pending work. Release/finalization (`:5430`) separately selects circle location, ends gesture or completes capture. Opening a surface does not itself execute its configured action.

### Gesture

Settings `GesturesSettingPage.SaveDataFromUi` (`0x060024E6`, `Quicker/Settings/Pages/Triggers/GesturesSettingPage.cs:91`) and `GesturesSettingPage.xaml` save trigger button (Right/Middle/X1/X2), start-window activation (`ChkActivateGestureStartPositionWindow`), track visibility/color/thickness (`ChkShowGestureTrack`, `ClrPickerValid`/`ClrPickerInvalid`, `SliderStrokeThickness` 0.5–25), action-name hint placement (`ChkShowActionName`, `ChkShowActionNameAtFixedPosition` toggling cursor-follow vs bottom-center pill), fade-out (`ChkEnableHideEffect`), unknown-gesture right-button replay (`ChkPlayback`), min-score (`SliderMinScore` 70–99), hover candidate list delay (`SliderGestureHintListDelayMs`) and repeat/key-confirmation options, with panel-trigger conflict checks.

Management UI splits per-app scenes and visual tiles: `GesturesManagePage.xaml` places a 200px `ExeListControl` scene sidebar beside `ExeGesturesSettingsControl.xaml`, which provides a per-app `ChkDisableGesture` toggle and a `WrapPanel` grid of `60x60` `GesturePreviewControl` (`ArrowPolyline`) cards (gray stroke = unbound, blue stroke = bound in current app, warm background = inherited global default, double-click/context menu to edit/copy/paste/remove). `AddGestureWindow.xaml` offers a multi-select preset tile tab (`PresetGestures.cs`) and a `450x450` left-button `InkCanvas` drawing tab with live normalized `100x100` preview. `GestureActionEditWindow.xaml` + `QuickActionEditor.xaml` show the `70x70` gesture preview, description, direct-trigger quick-action editor (including live `HotkeyEditorControl` capture) and key-triggered `SubActionMangeControl`. `GestureActionEditWindow.ElbV0Cchi8M` (`0x06007719`, `Quicker/View/Mouse/GestureActionEditWindow.cs:112`) validates QuickAction draft, preserves/creates identity and saves accepted GestureAction including SubActions/InheritGlobal/None. Per-executable control accepts modal true before replacing stored action (`ExeGesturesSettingsControl.Qb5VqS3f9xt`, `0x06006CAF`, source:517).

M `ixxEiddngmR` (`0x06004A59`, `:3983`) checks disable setting, combines global/current gesture definitions and creates/reuses one `GestureWindow` (`Modules/Gestures/gesturewindow.xaml` + `GestureVisualHost.cs`), sized to the active monitor working area with `WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST` (toggling `WS_EX_TRANSPARENT` on hide/end). `GestureVisualHost` paints the live stroke (starting with a dot, switching between invalid/valid stroke colors) and optional cursor-following text (`cursor + (30, 30)`), while `WrapperGestureName` renders the optional bottom-center dark translucent pill. `iDeV0iJBLa4` (`0x0600775B`, GestureWindow:233) resets result/duplicate guard, starts timer and shows/arms. Recognition (`:587`) compares probability to GestureMinScore; selection is not execution. Pause past `GestureHintListDelayMs` opens the horizontal `LbGestures` candidate strip (up to 7 matches).

End (`0x0600775E`, `:337`) disarms/stops timer/makes transparent through `ByuV0mBAHmD` (`0x0600775D`, `:326`), schedules cleanup, then invokes selected result once. `VXcV0xNhW6N` resolves InheritGlobal and dispatches Gesture/captured target; absent result may follow configured unknown-path replay. OnKeyDown (`0x0600776B`, `:757`) handles repeat/key subactions with key-name input and duplicate guards; Escape/key-code1 disarms without final action. Focus helper sets foreground/active captured HWND (`0x06007773`, `:1099`). Cleanup (`0x06007774`, `:1107`) ends track/hints/animation; not destruction on every gesture end. Cancelling interaction does not cancel an already dispatched action.

### Circle menu

`CircleMenuSettingPage.SaveDataFromUi` (`0x060024C1`, settings file:88) checks conflicting panel trigger and saves size/font/timeout/icon-label/screen/cursor/outer-circle settings. `CircleMenuActionEditWindow.CliVvfncMjw` (`0x06007601`, `Quicker/View/CircleMenu/CircleMenuActionEditWindow.cs:125`) requires title/valid quick operation, produces appearance/delay/subactions and accepts. `ExeCircleMenuSettingsControl.EditAction` (`0x06006B5B`, `Quicker/View/ExeSettingControls/ExeCircleMenuSettingsControl.cs:798`) stores accepted **json: + serialized result** by position, updates preview and saves. Other slots can hold action references or explicit empty overrides.

M (`:5588`) selects scene/disable/target and creates/reuses menu. TriggerShow (CircleMenuWindow:322) resets positions from global/current settings, ShowActivated=false, positions and starts timeout. Native show uses TOPMOST/NOACTIVATE/SHOWWINDOW (`:443`). Selection handler (`0x0600761F`, `:251`) **hides before dispatch**; CxwVvxjGcWv dispatches temp quick action with delay or ordinary ID. Release-location (`0x06007632/34`, `:835`) and keyboard (`0x06007636`, `:877`) determine valid selection. DoHide (`0x06007622`, `:280`) clears IsWorking/makes transparent/schedules native hide; `NtCVv3wTUbS` (`0x06007623`, `:293`) uses HIDEWINDOW/NOACTIVATE, not destruction. Timeout (`0x0600761B`, `:198`) hides/disposes timer. No action CTS is cancelled here.

### LeftButtonPlus and advanced rules

`LeftButtonPlusEditWindow` clones PowerKeyActionItem (`0x06002598`, `Quicker/Settings/Pages/Triggers/Editors/LeftButtonPlusEditWindow.cs:26`), collects short/long operations/data/notifications/disabled state, accepts Save and rejects Cancel (`0x0600259D/9E`, `:189`). Settings replaces item only on accepted modal result and saves enabled/actions/blacklist (`LeftButtonPlusSettingPage:801`, `:117`). Per-executable collection uses the shared persistence callbacks.

`PowerKeysService.d4a650sXdFo` (`0x060096FB`, `Quicker/Domain/PowerKeys/PowerKeysService.cs:695`) gates enabled, real pressed-left, blacklist/fullscreen/modifiers/injected/repeat before L dispatch. L `Q1N6iP8ic7L` (`0x060090FA`, `:179`) prioritizes executable rules then global/defaults. Worker `Ku8hjjZGsOy` (`0x06009101`, `:415`) **synthesizes left-button-up before operation**, arms long press when configured. `k1uhjCWWcml` (`0x06009106`, `:491`) rechecks secondary key still down before long operation. These state checks suppress additional invocation, not cancel root actions.

`MouseActionEditWindow.doSV0fA1V5t` (`0x0600773B`, `Quicker/View/Mouse/MouseActionEditWindow.cs:252`) requires rule name/valid operation and validates button/drag/double-click/modifier combinations; stores enabled/gesture kind/keys/button/process/location/fullscreen/activation settings. `ExeMouseActionsSettingsControl.Kw3V3pKCiSG` (`0x06006D3B`, profile-control file:324) replaces at original position or appends only accepted draft, refreshes and saves. Ordering affects runtime priority.

An advanced rule that opens DrawGestures/ShowCircleMenu/ScreenCapture ultimately uses **that surface's trigger**. Only QuickAction branch emits AdvancedMouseAction. Earlier pointing-window activation does not mean its target is forwarded to QuickActionRunner, whose target is null.

## Floating surfaces and dashboard

These operate on existing ActionItem/ActionProfile definitions; creating a floating surface is not creating/executing a new program.

| Surface | Create/reuse | Activation / lifetime |
| --- | --- | --- |
| FloatButton | `ActionEditMgr.FloatAction`, `0x06008AAA`, manager:1960 -> `kG6Lgd6rmkU6PFxuI0g8.Ow72gX6rW9Lls7uSVV2C.FloatAction`, `0x06009948`, `:28`: capability/support gates, position/default or saved size/process binding, construct/Show. Restore resolves current ItemId (`0x06008AAB`, manager:1976). | PreviewMouseUp checks valid action: left Shift edits, right Shift debugs, ordinary left executes; middle may close. Execution branch does not automatically close. |
| FloatPanel | `RestoreFloatPanelWindow`, `0x06008AAC`, manager:1998, resolves current profile and Show; PopupWindow also creates at:360. Constructor takes profile/placement/state; default pin setting when no saved state. | `vekVIIHIE6Y`, `0x06006277`, FloatPanelWindow:303: existing OriginAction, left Shift edit/right Shift debug. `QgDVIfx1Phr`, `0x06006278`, :417 hides if DoHideWhenClosing, otherwise closes. Middle close obeys preference. |
| TextFloatPanel | Existing text floating-panel surface; enabled by FloatSettings. | `Quicker/View/TextFloatPanelWindow.cs:305`: valid left OriginAction sends FloatPanel/empty/null, then DoHideWindow. The name does not imply text context. |
| DashboardWindow | AppServer.ShowDashboardWindow:1175/2220 -> PopupWindow.ShowDashboardWindow (`0x0600631E`, PopupWindow:2647): hide main panel, capture target, construct profile-filtered dashboard/Show; existing dashboard toggles close. | Constructor `0x06006223`, dashboard:54; load `0x06006225`, :111 creates shared profile panels. Position fills screen under pointer (`0x06006226`, :292). Valid left action dispatches DashboardWindow/target/empty and closes (`0x06006227`, :299); background/Escape close without dispatch. |

Global float defaults are saved by `Quicker.Settings.Pages.Basic.FloatSettings.SaveDataFromUi` (`0x06002816`, settings file:35): bind-process, panel pinned, restore-state and text-panel enablement. Surface hide/close is not action completion or cancellation.

## Screenshot: configuration, capture and autorun

`QuickScreenCaptureSettings.SaveDataFromUi` (`0x06002849`, `Quicker/Settings/Pages/Basic/QuickScreenCaptureSettings.cs:88`) stores enabled/trigger/modifier/AutoCopy/AutoSave/PinImage/AutoRunAction/AutoShowMenu without capturing.

1. M built-in rule/dispatcher opens or reuses DirectCaptureWindow (`0x06004A39`, `:1969`; `0x06004ADD`, `:6807`; `BQiEi9beUMN`, `0x06004A58`, `:3941`).
2. DirectCaptureWindow native setup applies tool/no-activate bits0x80/0x08000000 (`0x060077AF`, `Quicker/View/Main/DirectCaptureWindow.cs:52`); hook move updates rectangle. Cancel schedules IsCanceled=true/Close (`0x060077B8/BB`, `:128`, `:158`).
3. Release requires visible and not cancelled, captures endpoints, schedules close, waits200ms and invokes CaptureAreaAndShow (`M:7576`, `0x06004B0F`). Cancelled branch produces no bitmap/autorun.
4. CaptureAreaAndShow (`0x06004585`, `Quicker/Utilities/QuickScreenShot.cs:33`) normalizes inclusive rectangle, captures, optionally saves/pins/copies and separately invokes configured action with bitmap/rectangle/QuickScreenShot (`:140`). Menu is another optional branch; warnings are separate. No synchronous action-result consumer or automatic output paste.

Image-getter consumption flags still determine whether a later capture step uses supplied bitmap. Screenshot origin does not synthesize text/file-list input.

## HTTP server: step configuration to request and response

### Authoring and listener owner

H is registered `sys:httpserver`. Constructor (`0x0600590B`, `:272`) and initializer (`0x0600590C`, `:310`) define operation CreateFileServer/CloseServer/GetServerState; port0 auto-allocation; document path; HTTPS/server ID/idle close/notification; optional authentication; headCode/bodyCode/customRequest. Custom request is multiline advanced UseVarOrInput, one rule per line **path:HTTP methods:subprogram name**, for example `/api:GET,POST:HandleRequest`.

Generic ActionStepEditorWindow Save (`0x06007B1F`, `Quicker/View/X/ActionStepEditorWindow.cs:1201`) collects visible values/maps and common note/disabled/delay, rejects duplicate output destinations and accepts draft; saving the route definition does not start a listener. Parent action persistence remains the main editor's separate commit.

H.Execute (`0x06005906`, `:164`) -> common wrapper/generated `clTlc2A6Amr` (`0x06005910`, `:693`) -> create/close/state. Create `aU8VE2ChOPA` (`0x06005909`, `:193`) obtains inputs, creates temporary document directory if blank, allocates port if0 and passes **context.ActionId** plus routes into manager.

Manager `TNVfNfEtpKgZ96CtrFPv.pull9oEthA4Sa8nAdot2.T3tEtJmlgnT` (`0x06003C19`, `:74`) validates directory, closes same ID, constructs S with owner ActionId/HTML/routes/options, starts (`:124`) and registers (`:132`); optional idle timer polls every10seconds. Listener outlives creating step. `IZBEtjA1CP8` (`0x06003C18`, `:60`) explicitly stops/removes; idle handler `uDEEtMRrOh1` (`0x06003C17`, `:31`) closes expired listener. Creating action finish/CTS is not wired to listener-close in this path.

Route parser `rPhLt2E8qiNvNkxYfubu.k5vaVJE8xbwwmklBoOKt.ay8E83pyLdG` (`0x06003BFC`, `:61`) requires exactly3colon/fullwidth-colon fields, splits methods by comma/fullwidth comma and uppercases. Invalid rule throws at listener creation.

### Request acceptance and named input

S constructor (`0x06003C3B`, `:147`) subscribes GET/POST/HEAD/PUT/DELETE/OPTIONS. OPTIONS sets headers/200 without subprogram routing; HEAD/PUT/DELETE use custom route or404; POST routes custom first then ordinary upload path.

`MqDEtwo6Cvu` (`0x06003C41`, `:290`) considers configured rules in order. Method matcher (`0x06003C55`, `:1238`) accepts `*` or case-insensitive method; path matcher (`0x06003C54`, `:1231`) is case-insensitive exact **or Regex.IsMatch**, not implicitly anchored glob.

Named inputs are Path=AbsolutePath, QueryString=Url.Query, QueryDict=parsed collection and Method. Body-dependent branches add Body/Form for URL-encoded, Form/Files for multipart (uploads saved under resolved document location), or Body string for other content. Absent branches do not populate fields (`S:322`, `:342`, `:351`).

`S:405` invokes `AppServer.ExecuteActionSubProgram(ownerActionId, configuredSpName, namedInputs, ExtraData{HttpRequestEventArgs}, null)`. It does not treat request path as action ID. `ExecuteActionSubProgram` (`0x060087AC`, `Quicker/Domain/AppServer.cs:560`) creates root with empty InputParam/new PointTargetInfo/**NA**, checks XAction, runs RunSp with named dictionary, returns declared outputs and disposes (`:599`, `:642`). No request-disconnect token is supplied.

### Response output and finalization

First matched rule returns handled; Processed=false does not mean continue to next route.

| Output / branch | Behavior / anchor |
| --- | --- |
| Processed=true | Immediately returns handled; subprogram owns response through HttpRequestEventArgs; generic renderer skipped (`S:409`). |
| Otherwise | StatusCode default200, ContentType default text/html (`:413`); RespBody.ToString converted to UTF-8/AsText (`:429`), missing body only sets content type. Not generic object JSON serialization. |
| Headers | Converted to dictionary and applied **after body write** (`:470`). First Write already sends headers, so later collection additions cannot affect the sent response; special header setters can reject changes after sending. |
| Error | Catch writes error text/stack using AsText then sets StatusCode500 (`:495`). Write sends headers first; StatusCode setter then throws “The response is already being sent.” Missing action returns null and enters this error path. |

`SimpleHttp.ResponseExtensions.AsText` (`0x06001DC3`, `E/SimpleHttp/ResponseExtensions.cs:198`) sets length/encoding/type and synchronously writes bytes; it does not itself close. The installed `Quicker.3rd.dll` supplies the inherited implementation, exported separately under `thirdparty/Quicker.3rd/`:

- `WebSocketSharp.Server.HttpServer.processRequest(HttpListenerContext)` (`0x0600023F`, `WebSocketSharp/Server/HttpServer.cs:697`) invokes the method handler synchronously, then calls Response.Close. This also closes a Processed=true response after the custom handler returns unless already closed.
- `receiveRequest` (`0x06000241`, `:736`) queues each accepted request onto ThreadPool. Generated callback (`0x06000879`, `:1025`) catches handler/close exceptions, logs and force-closes the connection. It does not convert every failure into a fresh HTTP500.
- `ResponseStream.Write` (`0x06000544`, `WebSocketSharp/Net/ResponseStream.cs:285`) sends headers before writing. `flushHeaders` (`0x06000533`, `:102`) serializes status/headers and marks HeadersSent. `HttpListenerResponse.StatusCode.set` (`0x060004A7`, `WebSocketSharp/Net/HttpListenerResponse.cs:383`) rejects mutation after that flag. This establishes the late-header/late-error-status behavior above without a network test.
- HttpServer.stop/stopReceiving (`0x06000244/245`, server`:833`) stop WebSocket services/listener and join the receive thread for5000ms. Already queued ThreadPool subprogram calls have no token supplied by the request adapter; stopping a listener is not proof of cancelling their effects. A request-disconnect-to-RunSp cancellation contract or universal route deadline is not established.

## URI companion and IPC forwarding

The installed `QuickerStarter.exe` was exported separately under `starter/QuickerStarter/`. `QuickerStarter.Program.Main` (`0x06000004`, `Program.cs:31`) distinguishes explicit start/openfile from ordinary command forwarding. Ordinary forwarding requires an already-running Quicker process; otherwise it reports “Quicker未启动。请启动后重试。” and returns1. It uses the last argument or show:; a last option beginning with '-' becomes show:.

`PostIpcCmd` (`0x06000008`, `Program.cs:148`) strips a case-insensitive quicker: prefix, opens local QuickerIPCChannel with1000ms connection timeout and writes the command. DataReceived (`0x0600000F`, `:252`) prints reply/sets event. Console -c optionally sets seconds, default20; timeout reports error but the function still reaches return0. Nonconsole mode waits only0.5seconds before closing. Exit0 is therefore not action success/completion. Explicit StartQuicker (`0x06000006`, `:101`) waits up to40seconds for an existing process to exit, then starts Quicker through explorer; it is not ordinary URI cold-start-and-retry.

IpcServer creates QuickerIPCChannel (`Quicker/Domain/Services/IpcServer.cs:157`), reads UTF-8/dispatches/replies/closes (`oaJ6UFEyXDD`, `0x06008D65`, `:173`; alternate named-pipe callback `0x06008D67`, `:230`). Companion argv → prefix removal → actual pipe write → receiver/action dispatch is source-backed. Windows installer/protocol-registration command and actual OS association were not inspected. Named/numeric OtherMouse producer searches found only enum declaration.

## Limits

OtherMouse live producer and installer/OS protocol registration remain unestablished. Native hook/replay algorithms, gesture recognition mathematics and text-floater discovery are not inferred from caller names. This source reference does not certify native focus/placement/input, live HTTP clients or WPF acceptance. Hide/Close/stop suppresses the relevant surface/source, not automatically a dispatched action. See [coverage](quicker-coverage.md) for actual desktop evidence.

### Gesture overlay lifetime and Win10 idle acceptance

The installed Quicker 1.45.5.0 assembly exposes GestureWindow, GestureVisualHost, WrapperGestureName and the arm/dispatch members indexed above. Keep the passive work-area stroke, optional fixed or pointer-relative hint and single action on release. In Next, PlatformPipeClient creates one MouseGestureSession per connection. ObserveGestureLifecycle retires the native overlay independently of event delivery. PlatformCommandSequenceDispatcher routes prepare/hide through MouseGestureSession to WindowsPlatformAdapter.MouseGestures.cs (layered popup, no activation, hit-test transparency, SetWindowPos and visibility readback). Preserve this secondary hide and the pipe-wide stale-generation guard.

Desktop tools/mouse_gestures/application.rs owns the active session and deferred HudSurface::open in hud.rs. GPUI Kit 0.12.0 Root hosts a transparent popup with the existing small primary/secondary Tag and Label inside a custom trail canvas layout. Compact hints use device-pixel monitor bounds, not a full-work-area render target. Cancel outstanding paints on release. Retire an idle surface after two seconds; pause, disable, visuals-off and disconnect release immediately. Late opens, timers and results cannot change a newer session. Recreating a window must not restart the command sequence. Check real Win10 DWM load separately before, during and after repeated gestures; TestAppContext cannot certify compositor recovery.
