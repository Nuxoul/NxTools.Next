# Quicker event inputs and provider lifecycle

Version/export conventions: [reference index](quicker.md). Here `E/` is `expanded/Quicker/`, `N/` is `decompiled/Quicker/`. The provider table identifies exact full types; each source file is `namespace/type.cs` under either root. Unqualified coordinates below refer to E. These are producer-derived schemas, not a transcription of available-variable labels.

## Common configuration and dispatch

All dictionaries feed **filter/template → rendered InputParam → EventTrigger**, with **ExtraData=null/token=null**. They do not automatically become action variables, bitmap/file context or native event objects. [Invocation contracts](quicker-triggers.md) describe the shared execution boundary.

Registry `MVZbYSndFPuOi0Tlhka.xCFOEvn9YcQkCoquckj.kmdnrmw4IA` (`0x06002FFE`, `:47`) contains15provider groups /28registered event keys. P03–P05 are Win10+ only. Provider base `t2j6FJvMuj7aOHmTtHh.NAqQGdvp9q3i8pJPsfc` defaults to empty configuration fields (`0x06003031`, `:54`) and copies nonnull field defaults into initial Params (`0x06003032`, `:60`), except P10's override.

Start/Stop/Reset (`0x06003035/36/37`, base`:95`) reject duplicate start/mutation while running, attach/detach sources and clear tasks on reset. They do not create a cancellation source for queued work or clear throttle history. Registry reset admits enabled valid-machine/supported tasks with nonempty action, then starts providers with tasks.

- `KnoExZnqihtP9Nam6nx.aekcAmnxfWNBTKIfiqh.LYbn3AOHDq` (`0x06002FF4`, N`:11`) requests event values only for `$=`/`$$` ActionParam or `$=` filter. P01/P02 pass null otherwise.
- Common name matcher `Ax7B7Zn58DsD3PUKj0G.A0NjMBnGCUAh5sGG6lW.HCrngs2tV3` (`0x06002FF9`, N`:13`) accepts empty pattern, otherwise case-insensitive exact semicolon/fullwidth-semicolon alternatives or regex:. Regex errors reject. P02/P09 use their own matchers.
- Shared acceptance `fAkvjSXsJc` (`0x0600303C`, base`:159`) returns true without queueing while globally inactive/paused; otherwise filter failure rejects and accepted work is Task.Run. Thus SkipFurtherTasks can stop matching even without action execution.
- Filter `EZjvCqJdcm` (`0x0600303E`, `:191`) requires `$=`; evaluation errors reject.
- `<DoTriggerAction>d__25.MoveNext` (`0x06003052`, `:504`) preserves literal parameter or evaluates/interpolates dictionary values, throttles by **task ID plus rendered parameter**, records throttle time before delay, then uses Task.Delay without token. It does not recheck provider/global state or task membership after delay before dispatch (`:641`). Stop/reset do not cancel already queued delays/actions.
- `Quicker.Settings.Pages.Basic.AutoTriggers.EventTriggerTaskEditorWindow` (`E/Quicker/Settings/Pages/Basic/AutoTriggers/EventTriggerTaskEditorWindow.cs:184`) saves provider Params, action/filter/template, enable/machine/throttle/delay/SkipFurtherTasks; labels are display metadata, not value production.

## Provider source map

| ID | Full provider type | Normal-export producer anchors |
| --- | --- | --- |
| P01 | `UjOj292hnVUPe5XsmJJ.DBFo6B2l1YZOtnYDsFv` | 318,385 |
| P02 | `GYCCbm0lDhGYePQ1v8C.YJxCyO0HXS22FdO4IJ0` | 211 |
| P03 | `acit6b1v6XgeSsDG8Jg.pWPidO1nM0CkEcM6woQ` | 176,215,277 |
| P04 | `FDxiHgvKD0niUqtDHOC.XFI7HcvPf3Zj19GC6BC` | 220; generated E bodies |
| P05 | `gUFldgvSr3kbLoECtqc.br5o3CvDSPIxL80TnTu` | 142,199; generated E bodies |
| P06 | `OVYM9R1ZF193odFxBwT.R7JO9l1oJ2hZwojCPFj` | 204 |
| P07 | `kvhY8qn22HjU4sZcgS6.EWfl5un0cFSPWrE0CuR` | 175,235 |
| P08 | `t4Up1K1dVVe636vJImJ.jxHefR19SZpfTIyNZxg` | Generated E:268 |
| P09 | `GL5iMLvvCBjHW3seaRv.h9Y9CcvnVMdhksqxry6` | 139,207 |
| P10 | `AHWluK1Fl6LY9vZUc7C.KPnMJs17oZToGehTgAs` | 321,400 |
| P11 | `qRIymN16nf9XU2BG8u3.ytn9PJ1VTQeRNyCKKtW` | 349 |
| P12 | `MBlHfa0PHC3VXIyOo5S.bMffnY0ZMq5jHwmxTVp` | 228,253,324,338,381 |
| P13 | `XhlRme09tfBDj2cii3s.kbdJjp0g02KGPR1cFEU` | 113,128 |
| P14 | `F54cFK0mlr8YIG6llpj.VLR4KL0WWh5GDYqhnOX` | 237,334 |
| P15 | `gADfaK0DHLAIZOWPXTJ.kW4YGv0OTTBcKflkHYe` | 231 |

## Actual data, configuration and lifecycle

Types below are actual produced string/Int32/Int64/Boolean/Single/enum values, unless the external projected type is explicitly unresolved. Null dictionary is not a dictionary with nullable members.

### P01 — WindowActivated / WindowDeactivated

`fEv2j2TEoM` (`0x060031A1`, `:316`) conditionally builds data only when requested by the common needs-data predicate.

- Activated: Handle, WindowTitle, WindowClass, ProcessName, Pid, ExePath from ActivatedWindow, all **strings**. OldHandle/OldWindowTitle/OldWindowClass/OldProcessName/OldPid/OldExePath come from DeactivatedWindow, individually null when absent (`:385`).
- Deactivated: same unprefixed strings from DeactivatedWindow; New-prefixed peers from ActivatedWindow, accessed directly rather than null-normalized (`:330`).
- Config (`0x0600319B/9C`, `:39`): optional text title/class/process with picker tools; ProcChangeCondition NA/Pid/ProcName (default NA). Matching selects the corresponding old/new window and optional process-change requirement.
- Lifecycle (`0x0600319E/A3`, `:225`, `:424`): foreground event subscription; suppress same activated HWND, compute PID/program changes, queue matching tasks and honor SkipFurtherTasks. Stop detaches, with no cancellation of queued work.

### P02 — ProcessStarted / ProcessExited

`rB30sqFVoC` (`0x06003133`, `:209`) conditionally builds the same schema for both subtypes: ProcessName:string normalized lowercase without trailing .exe; ExeName/ExePath/Pid/**PPId**:string from WMI Name/ExecutablePath/ProcessId/ParentProcessId; ProcCount:Int32 sampled by Process.GetProcessesByName at dispatch.

Config (`0x06003136`, `:295`): required ProcessName with selector. Own matcher (`0x06003135`, `:266`) requires regex or lowercased ASCII-semicolon exact names; empty is not match-all. WMI creation/deletion watchers use WITHIN1 Win32_Process (`:119`), created only for requested subtypes. Stop stops retained watchers, without disposing/unsubscribing them (`0x0600312A/2B`, `:89`). Started matching honors SkipFurtherTasks only on shared acceptance; Exited breaks after name match regardless of filter acceptance (`0x06003131/32`, `:161`, `:183`).

### P03 — NetworkConnected / NetworkDisconnected

Connected producer `USG10MICYY` (`0x0600311C`, `:174`) supplies NetworkName:string from profile; IPAddress:string = first matching adapter host CanonicalName of Type1 or empty; ConnectivityLevel raw GetNetworkConnectivityLevel (projected boxed type unresolved); IsWlan/IsWwan:Boolean; InterfaceType raw IanaInterfaceType; InBps raw InboundMaxBitsPerSecond; SSID:string for WLAN else empty. External API suggests UInt32/UInt64 for the latter numeric properties, but their declarations are not exported here. Disconnected `UVE12FfKQa` (`0x0600311D`, `:273`) supplies **only NetworkName:string**, saved previous name or empty.

Connected config (`0x06003116/17`, `:41`): optional NetworkName picker and MinConnectivityLevel default1, options1/2/3; runtime requires level>=minimum. Disconnected has no fields. NetworkStatusChanged subscription (`0x06003119/1A`, `:147`) samples current profile in callback, emits disconnected for absent/zero level or connected otherwise, updates saved name. No initial sampling, equality deduplication or debounce. Stop unsubscribes.

### P04 — BluetoothDeviceConnected / BluetoothDeviceDisconnected

`f3Uv7sHbx6` (`0x06003061`, `:212`) supplies **DeviceName:string only**, matches subtype/name and suppresses first5seconds after start. Config requires DeviceName with Bluetooth picker (`:46`). DeviceWatcher attaches Added/Updated/Removed/EnumerationCompleted/Stopped (`0x0600305B/5C`, `:81`); generated Added (`0x06003077`, `:455`) resolves matching named devices and subscribes ConnectionStatusChanged. Removed (`0x0600307C`, `:616`) removes subscription/cache but does not itself emit Disconnected; Updated generated body has no update operation. Stop cleans watcher/device subscriptions and cache (`0x06003064`, `:266`). In-flight FromIdAsync and shared delay have no cancellation token.

### P05 — BluetoothDeviceInRange / BluetoothDeviceOutOfRange

InRange `yaVvWu1BZm` (`0x0600308D`, `:191`) supplies DeviceName:string from resolved/cached LE device and suppresses first15seconds. OutOfRange `YtavigmeBp` (`0x0600308C`, `:135`) supplies the same single key from cache, without that15second guard. Required config is DeviceName with LE picker (`:48`).

Advertisement watcher uses in threshold−70dBm/out−126dBm/20second timeout (`0x0600308A/8E/8F`, `:84`). Generated Received (`0x06003098`, `:325`) ignores stale sender/excluded addresses; −127RSSI emits out only for cached address, resolves new address/name and updates sighting time. No address/RSSI output fields. Stop unsubscribes/stops/nulls watcher and clears known devices, but not address exclusion list. Device resolution/shared action delays are not cancelled.

### P06 — DriveInserted

`lam1PxhqfB` (`0x060030D2`, `:123`) supplies DriveLetter:string first character (no colon); VolumeLabel/DriveType/RootDirectory/DriveFormat:string; TotalSize/TotalFreeSpace:Int64 from DriveInfo. Missing drive logs/skips. Property-read failure can leave defaults/partially read values because reads share a try block. Config uses optional **DriveVolumeLabel** and DriveLetter (`:36`); config key differs from output VolumeLabel. WMI volume watcher watches type2/3 but emits only insertion type2. Stop stops/unsubscribes/disposes/nulls (`0x060030D1/D3/D4`, `:114`, `:228`). No DriveRemoved key is registered.

### P07 — AudioDeviceActive / AudioDeviceUnplugged

`IMMNotificationClient.OnDeviceStateChanged` (`0x06003016`, `:131`) accepts only Active/Unplugged. Fields: DeviceName, DeviceId, State, IconPath, FriendlyName:string; **DataFlow:NAudio.CoreAudioApi.DataFlow enum**; VolumeLevel:Single raw MasterVolumeLevelScalar, not percent. Config optional DeviceName matches ID/device-friendly/friendly name (`:37`). Labels describe DataFlow as Text, but producer returns enum. Start registers MMDeviceEnumerator endpoint notifications; stop unregisters/disposes/nulls (`0x06003013/14/15`, `:106`). Other notification methods are empty, not additional event subtypes.

### P08 — KeyToggled

Generated `<>c__DisplayClass12_0.atoyAah93GPYkUjakQ7x.MoveNext` (`0x06003110`, `:218`) supplies KeyCode:string (Capital becomes CapsLock), KeyValue:Int32, IsLocked:Boolean newly read after50ms and emitted only if changed. Config Key default0(any), choices20/144/145 (`:70`). Hook subscription/stop (`0x06003103/104/105`, `:92`) detaches future input. Task.Delay(50) is uncancelled comparison, not coalescing debounce; already queued comparison may continue.

### P09 — BrowserUrlChanged

`GFPv0qh21S` (`0x060030AC`, `:133`) rejects empty URL, otherwise supplies Browser/EnvName/Url:string; Pid/TabId:Int32; IsActive:Boolean defaults true when absent; EventType:Int32 defaults2. `Quicker.Domain.Services.ActiveUrlChangedEventArgs` (`0x020010AC`, `N/Quicker/Domain/Services/ActiveUrlChangedEventArgs.cs:14`) proves EnvName is string despite Integer label. EventType1/2/3 meanings come from labels, not browser-side producer verification.

Config optional UrlPattern and OnlyActiveTab=false (`:34`); explicit false active flag rejects, null accepts. URL matcher uses lowercase literal regex: prefix or case-insensitive starts-with alternatives (`0x060030AD`, `:218`). Service event subscription/stop (`0x060030A9/AA/AB`, `:112`) has no equality deduplication/debounce. Browser click/connection models are not forwarded.

### P10 — FileSystemChange

`Nvm1RWNmBj` (`0x060030EC`, `:319`) supplies strings ChangeType, Name, FullPath, OldName, OldFullPath. Created/Changed/Deleted set old fields empty; Renamed uses old name/path. Error producer `pel1SukXqX` (`0x060030F0`, `:397`) uses ChangeType=Error, Name=exception message, other fields empty. Error is real despite incomplete ordinary-change labels.

Config (`0x060030E6/E3/E4`, `:30`, `:92`): Path folder picker, Filter, IncludeSubdirectories and WatchCreated/Changed/Deleted/Renamed/Error. Initial Params explicitly Filter=*.*, WatchCreated=true, other Watch*=false; include-subdirectory runtime fallback false. One watcher per task expands environment path, warns/skips missing directory, attaches configured callbacks. Stop disables/detaches/disposes/clears (`0x060030E7/E8/EA/E9`, `:188`). Sender maps directly to one task; SkipFurtherTasks does not arbitrate independent watchers. No coalescing/restart-on-error is established.

### P11 — ClipboardChanged

`yTd1M0hHgJ` (`0x060030BB`, `:348`) supplies exactly **cliptext:string**, read as UnicodeText after debounce, for every content branch:

| ContentType | Gate |
| --- | --- |
| ALL | Ignore-time gates only |
| TEXT | Nonempty UnicodeText and optional TextPattern regex |
| HTML | Html format present; cliptext remains UnicodeText |
| IMAGE | Bitmap present; no bitmap output |
| FILE | FileDrop present; no paths output |
| CUSTOM | Nonempty CustomTypes and exact GetDataPresent; no custom data read |

IgnoreQuickerGetSelected/IgnoreQuickerPaste suppress corresponding timestamp age<500ms. Config (`0x060030B2/B3`, `:43`) has optional ProcessName picker, ContentType (runtime ALL fallback), conditional CustomTypes/TextPattern and ignore booleans. No explicit field defaults are set.

Start/stop (`0x060030B5/B6/B7`, `:146`) owns ClipboardManager subscription/DebounceDispatcher; stop cancels pending100ms ApplicationIdle debounce. Callback `rJi1l6iiXS` (`0x060030B8`, `:171`) collects process-matching tasks and returns if none. Actual read happens later, not notification-time snapshot. **Final dispatch iterates all provider tasks instead of the passed matched list** (`:211`); per-task producer does not recheck process. One matching task can admit another task with a nonmatching process pattern, subject to content/filter/ignore gates. This is reachable with ordinary multiple configured tasks.

### P12 — Seven system-event keys

No provider-specific config fields (`0x06003146`, `:46`).

| Subtype | Actual data | Producer |
| --- | --- | --- |
| DisplaySettingsChanged | Null dictionary, no geometry | `KeX07jrpyP`, `0x06003150`, `:378` |
| SessionEnding | Null dictionary, no Reason/Cancel | `kNb0LoxAYP`, `0x0600314E`, `:316` |
| SessionSwitch | Reason:string from args enum.ToString | `TQf0cVl5xJ`, `0x0600314D`, `:252` |
| SessionLock | Same Reason, only matching lock reason | Same, `:268` |
| SessionUnlock | Same Reason, only matching unlock reason | Same, `:275` |
| UserPreferenceChanged | Category:string | `CG50f6ruWJ`, `0x0600314C`, `:227` |
| PowerModeChanged | Mode/status/battery fields below | `U5V0wEv8Mm`, `0x0600314F`, `:336` |

Power fields: Mode:string; PowerLineStatus/BatteryChargeStatus:Int32; PowerLineStatusName/BatteryChargeStatusName:string; BatteryLifePercent:Single; BatteryLifeRemaining/BatteryFullLifetime:Int32 with platform sentinel values retained. Labels incorrectly call status names Integer and duplicate BatteryLifeRemaining where producer actually provides BatteryFullLifetime. Lock/unlock provide Reason although their label branch does not enumerate it.

Microsoft.Win32.SystemEvents subscriptions are attached only for configured subtypes; switch/lock/unlock share SessionSwitch. Stop removes all five subscriptions (`0x06003148/4A/4B/49`, `:136`). No provider debounce.

### Timer base for P13–P15

`u8NXcgvHLurXMPm17L5.kfl23Wv6nwWWg3uTiOI` (`0x06003023`, `:18`) adds required Integer/NumberBox MaxRepeatCount=0(unlimited); start/stop subscribes/unsubscribes a shared clock (`0x06003024/26`, `:32`). Global timer is1000ms (`B0fhT36UBjkZC5pf1PNI.PAmwQ06UrhFeaSQyeJwt`, `:45`, `:78`). Bookkeeping `jtwBIg0YTIBMATgqEmL.yiHZ7R0kN2fq9Odxq7R` (`:13`) holds Int32 Repeat and separate Int64 last-trigger/start-reset clocks; constructor leaves them uninitialized. Counts track dispatch attempts, not completed actions.

### P13 — Repeat

`u5NpEHLxO4q` (`0x0600318C`, `:67`) passes **null dictionary**; no Repeat/Seconds output despite internal count. Config RepeatInternval (exact spelling) seconds=0 plus MaxRepeatCount (`0x06003188`, `:26`). Start/stop clears state (`0x0600318B/8A`, `:54`). Initial firing count is0; positive maximum N permits initial firing plus N repeats. Interval0 is accepted and eligible every timer tick. Queued shared actions are not cancelled.

### P14 — IdleTimeExpire / IdleEnd

IdleTimeExpire producer `dHj03muaFO` (`0x06003183`, `:332`) supplies Repeat:Int32 starting0 and Seconds:Int64 = selected-input idle milliseconds/1000. IdleEnd `T7p0xidP2A` (`0x06003181`, `:186`) supplies Seconds:Int64 from resumed selected-input timestamp gap, not current tick minus previous input; no Repeat.

Config (`0x0600317B`, `:27`): InputMethod ANY(default)/KEYBOARD/MOUSE, ExpireSeconds (IdleEnd default600; IdleTimeExpire no form default/runtime0). IdleTimeExpire also has RepeatInternval=0(no repeat)/MaxRepeatCount. Tick saves keyboard/mouse/any timestamps in finally (`0x06003180`, `:158`). IdleEnd requires previous any timestamp and changed any input; expire state is removed below threshold and repeats only at positive interval. Start/stop clears state/count, not saved input timestamps (`0x0600317E/7F`, `:146`).

### P15 — BusyTimeExpire

`eMu0SJ5jE0` (`0x06003176`, `:153`) supplies Repeat:Int32 incremented before output (first1) and Seconds:Int64 = tick minus start/reset clock/1000. Config ExpireSeconds=1800, RepeatInternval=0, **IdelResetSeconds**=30 (exact spelling) plus maximum (`0x06003170`, `:28`); missing ExpireSeconds runtime fallback is0.

Start initializes missing records' last-trigger only (`0x06003174`, `:101`); stop hook is empty (`0x06003173`, `:96`), so bookkeeping survives stop/start. Idle gap beyond IdelResetSeconds resets both clocks/count. **Until the first idle reset, start/reset clock remains zero**, so Seconds is raw clock-minus-zero, not elapsed busy time since enabling. Ordinary continuous use reaches this; after idle reset it measures from reset. Eligibility and output duration use different clock fields.

## Known limits and migration implications

Producer types prevail over labels. Window/process IDs are strings, browser IDs Int32, idle/busy seconds Int64 and audio DataFlow an enum. Lazy/null dictionaries and partially populated default values remain explicit. Provider Stop suppresses future subscriptions, not already queued shared effects; Clipboard debounce cancellation is narrower.

WinRT network projected boxed types are not fully established by exported signatures. Browser subtype meanings remain desktop labels, not extension-side verification. Device/native callback ordering, actual payloads and runtime outcomes were not exercised. The Clipboard process-filter and busy-duration gaps are reference facts, not desired NxTools behavior. Preserve NxTools committed-snapshot identity, explicit context fields, generation/cancellation/effect owners and payload-free diagnostics; no new event broker or automatic-event scope is approved by this research.
