# Quicker node catalog and parameter controls

Version/export method: [reference index](quicker.md). `D/` means `decompiled/`, `E/` means `expanded/`; `B/` is `Quicker/Quicker/Domain/Actions/X/BuiltinRunners/`, `V/` is `Quicker/Quicker/View/`, `F/` is `V/Forms/`, `T/` is `Quicker/Quicker/Modules/TextTools/`. Coordinates refer to exported text. This is a derived identity/control inventory, not implementation source or a claim of NxTools support.

[Per-node parameter-key evidence](quicker-node-ports.md) retains the direct input/output key declarations for every registered type. It is a declaration index; operation applicability, inherited common ports and dynamic interfaces still determine the effective form.

## Counting and registration authority

`Quicker.Domain.Actions.X.StepRunners.StepRunnerRegistry` (`0x020011B0`, `D/Quicker/Quicker/Domain/Actions/X/StepRunners/StepRunnerRegistry.cs:51`) owns a key-indexed dictionary and rejects duplicate keys. Initialization (`:82`) contains **139distinct Register(new T()) sites/types/keys**, in12primary categories. GetAllRunners returns this dictionary (`:336`). Secondary categories/favorites do not add nodes.

| Primary category | Types | Primary category | Types |
| --- | ---: | --- | ---: |
| Basic | 14 | Text | 11 |
| Image | 10 | Clipboard | 6 |
| Flow | 14 | System | 22 |
| Files | 10 | Compute | 14 |
| Network | 13 | Ui | 13 |
| SoftInteraction | 11 | Input | 1 |

There are141classes whose printed base/interface list directly contains IStepRunner. Unregistered `sys:test` (`0x02000AA2`, `D/Quicker/fhOM1KE1q3F9q2oGv27G/djslvaE1xsGXZd2bPx2J.cs:65`) and `sys:cloudObjectOperation` (`0x0200121F`, `D/B/CloudObjectOperationStep.cs:23`) are not included. Registered `sys:cloud_oss` is a different entry. FlaUI construction is inside registry try/catch (`:240`), so139is a **static registry-site count**, not a guarantee that every entry appears in a running installation.

## Parameter model and form generation

| Contract | Exact source / token | Meaning |
| --- | --- | --- |
| IStepRunner | `D/Quicker/Quicker/Domain/Actions/X/StepRunners/IStepRunner.cs:12`, `0x020011A8` | Identity, name/keywords/category/icon/help, step shape, risk/pro metadata. |
| IStepRunningInfo | Sibling `IStepRunningInfo.cs:14`, `0x020011A9` | Ordered ports, validation, Execute and summary. |
| StepInParamDef | Sibling `StepInParamDef.cs:17`, `0x020011AB` | Key/type/InternalType/default/name/help; multiline/required/pattern; choices/mode; control field; applicability/visibility; tools/replace/context hint; advanced/manual input/SkipEval. |
| StepOutParamDef | Sibling `StepOutParamDef.cs:16`, `0x020011AE` | Key/name/type/description, applicability, visibility and advanced/custom-type metadata; not the output value. |
| ActionStepParam | `D/B/../Storage/ActionStepParam.cs:8`, `0x020011A3` | VarKey versus textual Value. Expression/interpolation is a text protocol, not extra saved mode flags. |
| Main step form | `D/V/X/ActionStepEditorWindow.cs:410` | Creates output selectors and common error output; conditional fields react to control values. |

Public VarType (`0x02000006`, `D/Quicker.Public/Quicker/Public/Actions/VarType.cs:6`) has18named members: Text, Number, Boolean, Image, List, DateTime, Keyboard, Mouse, Enum, Dict, Form, Integer, Table, FormForDict, Object, Any, NA, CreateVar. **File, Folder and Color are not VarTypes.** Keyboard is obsolete in annotation but still used by registered KeyInputStep. The variable-creation list is a smaller deliberate subset, not all parameter enum values.

`InputParamEditorControl` (`0x02000E3B`, `D/V/X/Nodes/InputParamEditorControl.cs:315`) dispatches seven routes into six concrete editor classes:

| Condition | Editor |
| --- | --- |
| Boolean + Input | BooleanParamEditor |
| Form / FormForDict | FormParamEditor with forDict false/true |
| Enum + Input | EnumParamEditor |
| UseVarOnly with no existing Value | VariableParamSelector; legacy textual value can fall through |
| Key=texttools | TextToolsParamEditor |
| Remaining | VarAndValueParamEditor |

`VarAndValueParamEditor` (`0x02000E07`, `D/V/X/StepEditor/ParamEditors/VarAndValueParamEditor.cs:107`) combines manual/code, variable and predefined choices. It serializes VarKey/Value (`:291`), opens large CodeEditorWindow (`:773`) and applies helper results using replacement/append/semicolon/newline/comma policies (`:793`). A helper button is not a new serialized value type. Output selector supports unmapped/existing/create-and-map and dictionary subkeys; its builder passes null type filters, unlike input assignability rules.

Two operation-schema mechanisms coexist:

- Ordinary Enum control fields plus ValidForList/InvalidForList/VisibleExpression select applicable ports. One runner can contain many operations/options without adding registrations.
- BaseMultiOperationStep (`0x02000A9B`, `D/Quicker/Quicker/Actions/XActions/StepRunners/BaseMultiOperationStep.cs:24`) creates operation Enum, common stopIfFail/isSuccess, and operation-specific valid ports. Three registered subclasses define eight explicit operations: waitKeyboard `waitKeyDown,waitAllKeyUp`; htmlExtract `extractText,extractTable`; officehelper `execVBA,setFormats,executeMsoCommand,getProgId`. Inherited InputParams/OutputParams are not missing schemas.

Installed browsers, fonts, special folders and action-defined subprograms are dynamic choice producers, not fixed lists to fabricate from static constructors. Anchors: OpenUrlStep`:194`, GetFolderPathStep`:175`, Text/ShowTextStep`:189`, SubProgramStep`:317`.

## Complex authoring and runtime surfaces

| Family | Actual data / editor / runtime boundary | Source anchors |
| --- | --- | --- |
| File/folder/save path | Text/variable with contextual picker; single path or newline-joined multiple paths. Runtime selectFile/selectFolder are separate nodes. | Text-tool table below; picker cancel calls CancelSelection. |
| Color | RGB/ARGB text or active screen sample; no Color VarType. Runtime form combines palette/screen picker; ComputeColor can convert supplied text or sample current screen. | `D/F/Controls/FormColorSelectorControl.xaml.cs:28`; `D/B/Compute/ComputeColorStep.cs` located by token `0x02001388`. |
| Date/time | Generic dispatch has no universal DateTimeParamEditor. GetCurrentTime selects current clock, supplied string/timestamp/ms/date conversion. UserInput has text/multiline/number/date_time modes. | `D/B/GetCurrentTime.cs:391`; `D/B/UserInputStep.cs:173`; E UserInputStep`:1015`, `:1251` creates windows and attaches cancellation. |
| Image | Real Image value but no generic ImageParamEditor. Clipboard/capture/file/QR/Base64 produce images; metadata/read/display/process consume them. CaptureToFile helper returns a path, not an Image. | `D/B/Images/GetImageInfoStep.cs:445` sourceType var/file; helper token `0x020005FD`. |
| List | List variable or textual input; split/join/manage are explicit operations. Each outputs item/count; no universal nested-list editor. | Registered list/Each runners below. |
| Dictionary | Eleven operations: get,set,setOriginValue,remove,clear,keyList,valueList,reverse,queryStringToDict,dictToQueryString,dictToQueryStringNoEncode. Runtime dictionary form edits string/string data, not arbitrary nested typed objects. | `D/B/Dict/DictOperationRunner.cs:104`; `D/F/Controls/FormDictEditorControl.xaml.cs:32`. |
| Structured operation items | OperationItemEditor opens OperationEditorWindow and returns indent-text; rejects expression/interpolation in the inspected path. Distinct from generic JSON editing. | E helper `ta796GEVl3oV4W7ZNb9g/u69UhHEVHyXBTj6cdxEZ.cs:89`, `:192`. |
| Table schema | Variable editor opens TableDesignerWindow and applies accepted definition; TableFieldEditWindow edits fields. | `D/V/X/VariableEditorWindow.xaml.cs:443`; E variable editor`:1005`. |
| Runtime table | TableManageWindow takes DataTable/TableDef/read-only/selection/context, builds columns and offers cell/row selection with save/discard/cancel. Record editing builds form wrappers per schema field. | `D/Quicker/Quicker/Modules/Tables/TableManageWindow.xaml.cs:56`, `:150`, `:214`, `:346`; TableRecordEditWindow`:97`, `:260`. |
| Table operations | info,addRow,update,manage,select,clear,deleteRows,deleteColumns,importCsv,importJson,importExcel,export_text,exportExcel. Grid selection Cells/OneRow/OneRowRequired/Rows/RowsRequired is subordinate, not five runners. | `D/Quicker/Quicker/Actions/XActions/BuildinRunners/TableOperationStep.cs:1432`, `:1582`. |
| Form definition | FormParamEditor parses serialized Form, opens owned FormDesignerWindow, applies accepted ResultForm only. Variable/dict/dict_dynamic modes differ; dynamic definition is text List<FormField>. | `D/V/X/Controls/ParamEditors/FormParamEditor.cs:33`; `D/F/FormDesignerWindow.xaml.cs:210`; `D/B/Misc/FormStep.cs:225`. |
| Runtime form | FormStep deserializes, creates FormWindow, attaches cancellation, maps accepted values; field changes update visibility/context. Not a side-effect-free authoring preview. | `E/B/Misc/FormStep.cs:783`, `:877`, `:955`, `:1027`; `D/F/Controls/FormFieldWrapper.xaml.cs:214`. |
| Condition | Boolean variable/value plus recursive graph; helper builds expression text, not an independently stored predicate AST. | `D/Quicker/Quicker/Modules/ExpressionTester/BoolExpressionHelperWindow.xaml.cs:44`. |
| Loop | Repeat count/start/condition/delay/progress/count output; Each supports sequential/concurrent options including concurrency/timeout/wait-any/local context/failure. These are distinct semantics. | `D/B/RepeatStepRunner.cs:163`; `D/B/EachStepRunner.cs:223`. |
| Keyboard | Specialized KeyboardStepEditorWindow clones draft and records key/modifier/repeat/hold/interval; distinct from key-name/sendkeys helper. | `E/V/X/Nodes/StepListControl.cs:5666`; `D/V/X/KeyboardStepEditorWindow.xaml.cs:74`. |
| Selection/menu/panel/code | SelectStep single/multi runtime window has search, placement and cancellation. showmenu/customwindow/custompanel use their own structured text/layout/script definitions. Script nodes retain their own execution requirements. | `D/B/SelectStep.cs:326`; E SelectStep`:1522`, `:1749`; registry identities below. |

### Information source and timing

- GetSelectedText may use explicitly enabled InputParam, association ExtraData or active selection acquisition, including copy/UIA. Current Clipboard text/image/files and WaitClipboardChange are different sources/lifecycles.
- GetSysInfo mixes supplied context (text/image/trigger/action) and current machine/runtime reads. No input ports does not mean no observation. Only requested outputs may be produced.
- GetActiveProcessInfo reads actual foreground now; CheckProcessExists queries configured identity. GetWindowInfo has foreground, selection, saved pointing/current pointing, HWND/find/top/child modes. A captured HWND is stable identity, not frozen current attributes.
- GetChromeUrl can fall back to Ctrl+L/selection copy, affecting focus/Clipboard. Browser control mixes reads, navigation, mutation and scripts; an “info” name is not universal read-only behavior.
- GetSelectedFiles may consume supplied Files once or actively acquire current selection. GetExplorerPath includes navigation, not just reading.
- CheckFileExists reads current filesystem properties; ReadFile opens current content. Everything boundary is not native engine source. Supplied file path is not immutable content.
- DownloadStep performs a download and returns savedPath/downloadSize/eTag/contentMd5. **No dedicated existing-download-task query runner is registered.** This is not a source for NxTools task-query UI or a recommendation to add hashes.

Exact execution anchors: E GetSelectedTextStep`:459`; E GetSysInfoStep`:829`; E GetActiveProcessInfoStep`:310`; D GetWindowInfoStep`:480`; E GetChromeUrlStep`:183`; E File/GetSelectedFilesStep`:217`; D GetExplorerPathStep`:318`; D CheckFileExistsStep`:383`; D Network/DownloadStep`:200`.

## All registered text tools

Authority: `TextToolsProvider` (`0x020005DE`, `D/T/TextToolsProvider.cs`);31provider entries map to21implementation types. `TextToolsControl` builds tools (`:58`), dispatches pointer events (`:339`), caches factory instances (`:361`) and returns ValueSelected (`:508`) to the parameter editor. Runtime allowance defaults true (`TextToolItem.cs:72`, E`:102`); false restricts runtime use, not authoring availability. `Custom` and `ExtraSelectMenu` are contextual additions; `Na` is sentinel, not another registered global tool.

| Tool | Provider line | Implementation token | Runtime allowed |
| --- | ---: | --- | --- |
| EditInCodeWindow | 46 | `0x02000605` | false |
| SelectSingleFile | 55 | `0x0200061A` | true |
| SelectMultiFile | 63 | `0x0200061A` | true |
| SelectSingleFolder | 71 | `0x0200061B` | true |
| SelectSavePath | 79 | `0x0200061D` | true |
| SelectWindowClass | 109 | `0x02000626` | false |
| SelectWindowTitle | 118 | `0x02000626` | false |
| SelectWindowHandle | 127 | `0x02000626` | true |
| SelectKeyName | 136 | `0x02000608` | true |
| SelectSendKeysData | 144 | `0x02000608` | true |
| SelectKeyCode | 152 | `0x02000608` | true |
| SelectLocationArea | 160 | `0x020005E1` | true |
| SelectLocationPoint | 168 | `0x020005E4` | true |
| SelectProcessPath | 189 | `0x02000626` | true |
| SelectProcessName | 203 | `0x02000626` | true |
| SelectProfileExe | 212 | `0x02000613` | true |
| SelectRelativePoint | 230 | `0x020005E7` | true |
| CaptureToFile | 238 | `0x020005FD` | true |
| SelectColor | 246 | `0x02000616` | false |
| ColorPicker | 255 | `0x02000600` | false |
| ColorPickerArgb | 264 | `0x02000600` | false |
| SelectIcon | 273 | `0x0200061C` | true |
| SelectActionId | 281 | `0x02000619` | true |
| SelectActionName | 289 | `0x02000619` | true |
| SelectControlXPath | 297 | `0x02000602` | true |
| BoolExpressionHelper | 305 | `0x020005FA` | false |
| OperationItemEditor | 314 | `0x02000610` | true |
| SelectBluetoothDevice | 323 | `0x020005EA` | true |
| SelectBluetoothLEDevice | 332 | `0x020005EA` | true |
| SelectNetworkProfile | 341 | `0x0200060C` | true |
| SelectWebElementSelector | 350 | `0x02000622` | true |

TextToolsParamEditor/TextToolsSelectorControl configure the **set of enabled helpers**, serializing comma-separated identifiers. That selector is different from invoking a helper to fill a parameter (`D/V/X/Controls/ParamEditors/TextToolsParamEditor.cs:20`; `D/V/Controls/TextToolsSelectorControl.xaml.cs:28`).

## All runtime form-control families

Public InputMethod has17members; None creates no field and Separator is layout. FormFieldWrapper dispatches the remaining15value/display families (`D/F/Controls/FormFieldWrapper.xaml.cs:214`). All following files are `D/F/Controls/<Control>.xaml.cs`; line columns locate Init/GetInputValue/Validate/UpdateValue respectively.

| Control / token | Lines | Interaction / value boundary |
| --- | --- | --- |
| FormCheckboxControl `0x02000D3C` | 32/63/70/104 | Boolean checkbox |
| FormCheckComboBoxControl `0x02000D3D` | 39/113/124/153 | Multiple selected keys; Text variable returns semicolon string, otherwise List<string> |
| FormColorSelectorControl `0x02000D40` | 46/55/63/96 | Palette/screen picker returns color text |
| FormDatePickerControl `0x02000D41` | 43/52/59/121 | OnlyDate chooses date versus datetime widget |
| FormDictEditorControl `0x02000D42` | 32/40/47/71 | String-backed dictionary editing |
| FormDisplayControl `0x02000D44` | 31/38/45/67 | Read-only display, not editable text |
| FormDropdownControl `0x02000D45` | 37/79/97/138 | Returns selected operation-item Key, not label |
| FormEditWithAutoCompleteDropdownControl `0x02000D48` | 40/101/108/152 | Filterable suggestions plus manual entry |
| FormEditWithDropdownControl `0x02000D4A` | 43/124/131/179 | Editable dropdown with tools |
| FormFontFamilySelector `0x02000D4E` | 37/106/113/142 | Installed fonts |
| FormNumberBox `0x02000D50` | 41/97/104/139 | Numeric up/down, type/precision/range |
| FormPasswordControl `0x02000D51` | 30/43/50/90 | Masked string, requiredness/length; not a secret-safe storage type |
| FormSliderControl `0x02000D52` | 38/109/116/145 | Range/tick/snap policy, text value display |
| FormTextBoxControl `0x02000D53` | 51/165/182/329 | Text/tools/settings, converts to associated variable type |
| FormTextEditorControl `0x02000D54` | 58/120/127/180 | TextBoxWithTools, text/focus change events |

## Complete registered node roster

Rows are exact Key, reference label/resource symbol, TypeDef token and **StepRunnerRegistry source line**. Resource expressions are left as symbols rather than invented installed-language labels. A token resolves the precise class even for obfuscated namespaces and exceptional `Actions/XActions/BuildinRunners` paths. Parameter metadata/execution must be read from that class and any base schema; registry membership alone is not algorithm or native acceptance.

### Basic (14)

| Key / name | Type / token | Registry line |
| --- | --- | ---: |
| `sys:MsgBox` — 弹窗提示或确认 | `MessageBoxOutputRunner` / `0x02001300` | 82 |
| `sys:notify` — 提示消息 | `NotifyStep` / `0x02001280` | 83 |
| `sys:delay` — 等待时间 | `WaitTimeRunner` / `0x02001299` | 84 |
| `sys:runScript` — 运行脚本 | `RunScriptStep` / `0x02001325` | 123 |
| `sys:comment` — 注释 | `CommentStep` / `0x02001317` | 193 |
| `sys:getSelectedText` — 获取选中的文本 | `GetSelectedTextStep` / `0x020011E4` | 194 |
| `sys:run` — 运行或打开 | `RunOrOpenStep` / `0x0200128E` | 211 |
| `sys:keyInput` — 模拟按键A（录入） | `KeyInputStep` / `0x020011E8` | 228 |
| `sys:sendKeys` — 模拟按键B（参数） | `SendKeysStep` / `0x02001293` | 229 |
| `sys:mouse` — 鼠标输入 | `MouseInputStep` / `0x020011E9` | 231 |
| `sys:openUrl` — CommonStrings.Common_ActionType_OpenUrl | `OpenUrlStep` / `0x020011EE` | 233 |
| `sys:outputText` — 发送文本到窗口 | `OutputTextStep` / `0x02001286` | 235 |
| `sys:userInput` — 用户输入 | `UserInputStep` / `0x020011FE` | 296 |
| `sys:select` — 用户选择 | `SelectStep` / `0x020011F0` | 297 |

### Text (11)

| Key / name | Type / token | Registry line |
| --- | --- | ---: |
| `sys:joinList` — 列表合并成文本 | `JoinListStep` / `0x020012A8` | 116 |
| `sys:splitString` — 拆分文本为列表 | `SplitStringStep` / `0x020012BD` | 117 |
| `sys:showText` — 文本窗口 | `ShowTextStep` / `0x020012B1` | 126 |
| `sys:charInfo` — 获取字符信息 | `CharInfoStep` / `0x0200129F` | 142 |
| `sys:stringProcess` — 文本处理 | `StringProcessStep` / `0x020011FC` | 168 |
| `sys:enc` — 加密/解密/哈希 | `ShbHgdE0ijHFFI58VbeN` / `0x02000AAC` | 169 |
| `sys:regexExtract` — 正则提取 | `RegexExtractStep` / `0x020012AF` | 172 |
| `sys:strReplace` — 替换文本 | `StringReplaceStep` / `0x020012C0` | 173 |
| `sys:formatString` — 组合成文本 | `FormatStringStep` / `0x020012A2` | 174 |
| `sys:jsonExtract` — 提取JSON内容 | `JsonExtractStep` / `0x020012AA` | 175 |
| `sys:textCounter` — 字数统计 | `TextCounterStep` / `0x020012C2` | 222 |

### Image (10)

| Key / name | Type / token | Registry line |
| --- | --- | ---: |
| `sys:imageinfo` — 读取图片信息 | `GetImageInfoStep` / `0x02001342` | 108 |
| `sys:whiteboard` — 手写板 | `DrawStep` / `0x0200133F` | 109 |
| `sys:showImage` — 显示图片 | `ShowImageStep` / `0x02001352` | 124 |
| `sys:tempImgBed` — 临时图床 | `TempImageBedStep` / `0x02001358` | 125 |
| `sys:screenCapture` — 屏幕截图 | `CaptureStep` / `0x02001339` | 141 |
| `sys:readQrCode` — 识别二维码 | `ReadQRcodeStep` / `0x02001349` | 223 |
| `sys:imgProcess` — 图片处理 | `ImageProcessStep` / `0x02001346` | 224 |
| `sys:createQrCode` — 生成二维码 | `CreateQRCodeStep` / `0x0200133C` | 225 |
| `sys:searchBmp` — 屏幕找图/找色/找字 | `SearchBmpStep` / `0x0200121A` | 232 |
| `sys:imgToBase64` — 图片/Base64转换 | `ToBase64StringStep` / `0x0200135A` | 234 |

### Clipboard (6)

| Key / name | Type / token | Registry line |
| --- | --- | ---: |
| `sys:waitClipboardChange` — 等待剪贴板内容改变 | `WaitClipboardChangeStep` / `0x02001297` | 89 |
| `sys:fileToClipboard` — CommonStrings.WriteFileToClipboardStep_Name | `WriteFileToClipboardStep` / `0x020011E2` | 118 |
| `sys:getClipboardFiles` — CommonStrings.GetClipboardFileListStep_Name | `GetClipboardFileListStep` / `0x020011D8` | 164 |
| `sys:getClipboardText` — CommonStrings.GetClipboardTextStep_Name | `GetClipboardTextStep` / `0x020011DD` | 195 |
| `sys:getClipboardImage` — CommonStrings.GetClipboardImageStep_Name | `GetClipboardImageStep` / `0x020011DB` | 196 |
| `sys:writeClipboard` — CommonStrings.WriteClipboardStep_Name | `WriteClipboardStep` / `0x020011E0` | 226 |

### Flow (14)

| Key / name | Type / token | Registry line |
| --- | --- | ---: |
| `sys:if` — 如果/否则 | `IfStepRunner` / `0x02001213` | 85 |
| `sys:simpleIf` — 如果 | `SimpleIfStepRunner` / `0x02001217` | 86 |
| `sys:each` — 每个 | `EachStepRunner` / `0x0200120B` | 87 |
| `sys:repeat` — 重复 | `RepeatStepRunner` / `0x02001215` | 88 |
| `sys:stop` — 停止(return) | `StopActionStep` / `0x02001219` | 93 |
| `sys:break` — 跳出循环(break) | `BreakStep` / `0x02001209` | 119 |
| `sys:continue` — 跳过后续步骤(continue) | `ContinueStep` / `0x0200120A` | 120 |
| `sys:group` — 步骤组 | `GroupStepRunner` / `0x0200120F` | 128 |
| `sys:runAction` — 运行或停止动作 | `RunActionStep` / `0x02001240` | 147 |
| `sys:subprogram` — 运行子程序 | `SubProgramStep` / `0x02001244` | 148 |
| `sys:csscript` — 运行C#代码 | `RunCsScriptStep` / `0x020012D2` | 149 |
| `sys:pythonscript` — 运行Python代码 | `RunPythonScriptStep` / `0x020012DC` | 150 |
| `sys:jsscript` — 运行Javascript代码 | `RunJsScriptStep` / `0x020012D8` | 151 |
| `sys:dependencycheck` — 检查和下载依赖 | `DependencyCheckStep` / `0x02000AA8` | 207 |

### System (22)

| Key / name | Type / token | Registry line |
| --- | --- | ---: |
| `sys:activateProcessMainWindow` — 激活进程主窗口 | `ActivateProcessMainWindowStep` / `0x02001259` | 90 |
| `sys:checkProcessExists` — 检查程序已启动/获取进程信息 | `CheckProcessExistsStep` / `0x02001263` | 91 |
| `sys:fileSystemWatch` — 文件系统监控 | `zX3BgcVHa18rUpGJfDml` / `0x02000AE9` | 92 |
| `sys:getSelectedFiles` — 获取选择的文件(夹)/选择特定文件 | `GetSelectedFilesStep` / `0x0200136B` | 110 |
| `sys:getSysInfo` — 获取系统或动作信息 | `GetSysInfoStep` / `0x02001278` | 139 |
| `sys:playSound` — 播放声音 | `PlaySoundStep` / `0x02001288` | 143 |
| `sys:recordSound` — 录制声音/语音识别 | `xG0jVYVlsmW3IuxKBRio` / `0x02000AF1` | 144 |
| `sys:sendMessage` — 向窗口发送消息 | `SendMessageStep` / `0x02001295` | 145 |
| `sys:windowOperations` — 窗口操作 | `WindowOperationStep` / `0x0200129D` | 146 |
| `sys:keyoperation` — 按键操作 | `KeyOperationStep` / `0x020012C7` | 153 |
| `sys:getExplorerPath` — 获取资源管理器路径/跳转路径 | `GetExplorerPathStep` / `0x0200126D` | 165 |
| `sys:getWindowTitle` — 获取窗口信息/查找窗口 | `GetWindowInfoStep` / `0x0200127B` | 166 |
| `sys:getActiveProcessInfo` — 获取前台进程信息 | `GetActiveProcessInfoStep` / `0x02001267` | 167 |
| `sys:getFolderPath` — 获取系统路径 | `GetFolderPathStep` / `0x02001275` | 177 |
| `sys:getCurrentTime` — 获取日期时间 | `GetCurrentTime` / `0x0200126B` | 205 |
| `sys:restoreActiveWindow` — 恢复活动窗口 | `RestoreActiveWindowStep` / `0x0200128C` | 236 |
| `sys:audioControl` — 音频设备 | `AudioControlStep` / `0x02000B46` | 259 |
| `sys:shelloperation` — Shell文件操作 | `ShellOperationStep` / `0x02000AF8` | 261 |
| `sys:quickeroperations` — Quicker操作 | `QuickerOperationStep` / `0x02001235` | 273 |
| `sys:winservice` — Windows服务和注册表 | `WinServiceStep` / `0x02000AA4` | 278 |
| `sys:SelectFileInExplorer` — 在资源管理器中定位文件 | `SelectFileInExplorerStep` / `0x02001291` | 295 |
| `sys:imeControl` — 输入法状态 | `ImeControlStep` / `0x020012D0` | 302 |

### Files (10)

| Key / name | Type / token | Registry line |
| --- | --- | ---: |
| `sys:GenTempFilePath` — 生成临时文件路径 | `GenerateTempFileStep` / `0x02001369` | 106 |
| `sys:WriteImageFile` — 写入图片文件 | `WriteImageFileStep` / `0x0200135D` | 107 |
| `sys:fileOperation` — 文件和目录操作 | `FileOperationStep` / `0x02001364` | 122 |
| `sys:checkPathExists` — 检查路径/获取文件信息 | `CheckFileExistsStep` / `0x0200125D` | 134 |
| `sys:stateStorage` — 状态存取 | `StateStorageStep` / `0x02001327` | 140 |
| `sys:pathExtraction` — 提取文件路径信息/生成路径 | `PathExtractionStep` / `0x020012AD` | 176 |
| `sys:WriteTextFile` — 写入文本文件 | `WriteTextFileStep` / `0x02001378` | 208 |
| `sys:zip` — Zip压缩打包 | `ZipStep` / `0x0200137B` | 209 |
| `sys:everythingsearch` — 使用Everything搜索文件 | `EverythingSearchStep` / `0x02001360` | 210 |
| `sys:readFile` — 读取文件 | `ReadFileStep` / `0x0200136F` | 227 |

### Compute (14)

| Key / name | Type / token | Registry line |
| --- | --- | ---: |
| `sys:compute` — 计算 | `ComputeStep` / `0x02001318` | 121 |
| `sys:randomNum` — 生成随机数 | `RandomStep` / `0x020012FF` | 127 |
| `sys:assign` — 赋值 | `AssignValueStep` / `0x02001314` | 129 |
| `sys:listOperations` — 列表操作 | `ListOperationRunner` / `0x0200132B` | 130 |
| `sys:manageList` — 管理和排序列表 | `ManageListStep` / `0x02001335` | 131 |
| `sys:dictOperations` — 词典操作 | `DictOperationRunner` / `0x02001380` | 138 |
| `sys:numberprocess` — 数字转换与处理 | `NumberProcessStep` / `0x02000AB1` | 170 |
| `sys:newGuid` — 生成Guid | `CreateGuidStep` / `0x0200131A` | 206 |
| `sys:computeTime` — 计算时间 | `ComputeTimeStep` / `0x0200138D` | 274 |
| `sys:color` — 屏幕取色/颜色转换与计算 | `ComputeColorStep` / `0x02001388` | 275 |
| `sys:numCompare` — 比较数字 | `NumCompareStep` / `0x02001205` | 298 |
| `sys:strCompare` — 比较文本 | `StrCompareStep` / `0x02001207` | 299 |
| `sys:tableoperation` — 表格数据操作 | `TableOperationStep` / `0x02000B04` | 326 |
| `sys:dboperation` — 数据库查询 | `DatabaseOperationStep` / `0x02000B01` | 327 |

### Network (13)

| Key / name | Type / token | Registry line |
| --- | --- | ---: |
| `sys:websocket` — Websocket | `AXpOhaV6EdWvYCbrqJ4N` / `0x02000ADE` | 114 |
| `sys:mathocr` — 公式识别 | `MathOcrStep` / `0x02000AD1` | 115 |
| `sys:basic-ocr` — 基础OCR | `OcrStep` / `0x0200130B` | 160 |
| `sys:clouddata` — 云状态存取 | `CloudDataStep` / `0x0200121D` | 181 |
| `sys:ai` — AI 调用 | `BZZaAKE2ddfTOaZbIemq` / `0x02000AB5` | 182 |
| `sys:cloud_oss` — 第三方云存储/图床 | `KfRdqnEz5Qx2rXjvqKcn` / `0x02000AC4` | 183 |
| `sys:translation` — 机器翻译/词典 | `bv6uq4VVSv6bl61lXQ0J` / `0x02000ADB` | 184 |
| `sys:htmlExtract` — 提取HTML内容 | `HtmlExtractStep` / `0x020012A4` | 276 |
| `sys:http` — HTTP请求 | `HttpStep` / `0x0200122A` | 300 |
| `sys:httpserver` — HTTP服务器 | `HkDVWoVEv9wnpKHThxcg` / `0x02000ACE` | 301 |
| `sys:smtp` — SMTP发送邮件 | `SmtpStep` / `0x0200122F` | 303 |
| `sys:tempcloudstore` — 临时云存储 | `TempCloudStoreStep` / `0x02001231` | 304 |
| `sys:download` — 下载文件 | `DownloadStep` / `0x02001306` | 305 |

### Ui (13)

| Key / name | Type / token | Registry line |
| --- | --- | ---: |
| `sys:selectFolder` — 选择文件夹 | `SelectFolderStep` / `0x02001374` | 135 |
| `sys:selectFile` — 选择文件 | `SelectFileStep` / `0x02001371` | 136 |
| `sys:showWaitWin` — 显示等待窗口 | `ShowWaitWinStep` / `0x020011F7` | 137 |
| `sys:waitKeyboard` — 等待按键 | `WaitKeyboardStep` / `0x020012E0` | 152 |
| `sys:playRecords` — 重放键鼠操作 | `PlayRecordStep` / `0x02001320` | 154 |
| `sys:record` — 录制键鼠操作 | `RecordStep` / `0x02001322` | 155 |
| `sys:form` — 多字段表单 | `FormStep` / `0x0200131C` | 156 |
| `sys:reportProgress` — 显示进度条 | `ReportProgressStep` / `0x02001233` | 258 |
| `sys:customwindow` — 自定义窗口 | `YDK2t6VMFABE6ArxstOl` / `0x02000B19` | 260 |
| `sys:textSelectTools` — 辅助选择工具 | `TextToolsStep` / `0x02000B2B` | 262 |
| `sys:showmenu` — 显示菜单 | `ShowMenuStep` / `0x02000B27` | 263 |
| `sys:webview2` — WebView2浏览器窗口 | `WebView2Step` / `0x0200138F` | 314 |
| `sys:custompanel` — 自定义操作窗 | `KRhhrOVh1dWfEw1qBoaE` / `0x02000B0F` | 332 |

### SoftInteraction (11)

| Key / name | Type / token | Registry line |
| --- | --- | ---: |
| `sys:getChromeUrl` — 获取浏览器网址 | `GetChromeUrlStep` / `0x02001269` | 171 |
| `sys:flauiautomation` — 窗口界面控制(FlaUI) | `FlaUiAutomationStep` / `0x020012C4` | 242 |
| `sys:excelObjects` — Excel对象操作 | `ExcelObjectOperationsStep` / `0x020012E6` | 253 |
| `sys:chromecontrol` — 浏览器控制 | `S8C8D8HhsetfV13FdP6L` / `0x02001248` | 254 |
| `sys:autocadcontrol` — AutoCAD控制 | `iMu80TVtjxPBHdM3X2PM` / `0x02000B5D` | 255 |
| `sys:rhinocontrol` — Rhino软件控制 | `q8Src8VtRLIvOlXiv5x6` / `0x02000B5F` | 256 |
| `sys:adobesoftscontrol` — Adobe系列软件控制 | `a5krTcV8xqD9KKgdqsJl` / `0x02000B5B` | 257 |
| `sys:uiautomation` — 窗口界面控制 | `UiAutomationStep` / `0x020012C9` | 277 |
| `sys:excelreadwrite` — Excel文件读写 | `gRUV8pV6clhiUBtYJprw` / `0x02000AE0` | 315 |
| `sys:officehelper` — Office软件辅助 | `rxUwbvVNoZcW5vjIjhYZ` / `0x02000B6A` | 316 |
| `sys:excelRange` — Excel区域操作 | `ExcelRangeOperationStep` / `0x020012EF` | 317 |

### Input (1)

| Key / name | Type / token | Registry line |
| --- | --- | ---: |
| `sys:inputScript` — 多步骤输入 | `E1E7qTE2o2hcYVxSkRJJ` / `0x02000AAF` | 230 |

## Limits

The complete roster is a static catalog inventory. Conditional dependencies, entitlements, browser/native/Office integrations and actual runtime choices were not exercised. Parameter construction occurrences, option constructors and nested operation choices are not effective port counts or additional nodes. Split/obfuscated metadata assignments must be resolved against actual returned arrays and operation applicability before changing a particular NxTools interaction. No bulk implementation or resource assets are included here; [coverage](quicker-coverage.md) separates source inspection from live acceptance.
