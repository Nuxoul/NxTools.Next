# Clipboard image memory reference comparison

Source review: 2026-11-27. Three public Windows-capable clipboard managers were shallow-cloned to `D:\Code\Clipboard.References`. Star counts are GitHub API observations on that date, not performance evidence.

## Repositories

| Project | Stars | Local checkout | Inspected commit |
| --- | ---: | --- | --- |
| [CopyQ](https://github.com/hluk/CopyQ) | 12,712 | `D:\Code\Clipboard.References\CopyQ` | `1975a4d19086f3501ceeb5e531da509dc6b7ef99` |
| [Ditto](https://github.com/sabrogden/Ditto) | 7,534 | `D:\Code\Clipboard.References\Ditto` | `a80fd3536bc407cac8cce43b5682022282ace983` |
| [EcoPaste](https://github.com/EcoPasteHub/EcoPaste) | 7,618 | `D:\Code\Clipboard.References\EcoPaste` | `5139d30b0f4c1309356a9b308c05092f1038bc9b` |

Paths below are relative to the named checkout. EcoPaste's locked registry dependencies `clipboard-rs 0.3.5` and `clipboard-win 5.4.1` were also downloaded and source-inspected; no dependency build was run. Registry source can be retrieved from the [clipboard-rs release](https://crates.io/crates/clipboard-rs/0.3.5) and [clipboard-win release](https://crates.io/crates/clipboard-win/5.4.1).

## Comparison

| Boundary | CopyQ | Ditto | EcoPaste |
| --- | --- | --- | --- |
| Ordinary capture | Obtain a QImage and encode requested image MIME representations | Read available configured formats into owned HGLOBAL blocks | Prefer existing PNG bytes and parse dimensions without decoding; decode/re-encode non-PNG sources |
| Capture rewrites system clipboard | Not in the default monitoring chain | Not in ordinary capture | No image writeback in the ordinary watcher chain |
| History payload | Encoded MIME map; larger payloads use external files on persistence | Original per-format SQLite BLOBs, including PNG and DIB when available | PNG files; database item carries file name, dimensions and size |
| Explicit history writeback | Encoded MIME bytes plus decoded QImage, delegated to Qt | Restore saved formats and transfer HGLOBAL ownership to OLE | Decode PNG; dependency writes PNG plus CF_BITMAP |
| Temporary image lifetime | Qt value objects and shared ownership | Native owners, destructors and GlobalFree; OLE owns published handles | Rust owned buffers drop at scope end; Windows owns successfully published bitmap |
| Important qualification | Full decoding/re-encoding and interprocess copies still exist | Multiple source formats and SQLite binding can overlap full-size copies | Non-PNG capture, thumbnails and history writeback still decode full images |

None of these source reviews establishes a lower measured peak or idle working set than PlatformHost. C++/Rust object release and .NET collection are different mechanisms; neither implies that the allocator immediately returns all freed pages to Windows.

## CopyQ

### Capture and internal normalization

`ClipboardServer::startMonitoring` starts a separate `--clipboard-access monitorClipboard` process (`src/app/clipboardserver.cpp:294`). Windows changes flow through `WinPlatformClipboard` (`src/platform/win/winplatformclipboard.cpp:17`) to `ClipboardMonitor::onClipboardChanged` (`src/app/clipboardmonitor.cpp:110`) and `DummyClipboard::data` (`src/platform/dummy/dummyclipboard.cpp:38`).

`cloneData` in `src/common/common.cpp:159` collects requested image formats, obtains one QImage and encodes requested representations via `cloneImageData` (`:57`). When requested text is present it skips binary image formats, avoiding expensive image generation from applications such as spreadsheets. `ClipboardDataGuard::getImageData` first asks Qt for imageData; only its fallback reads PNG/BMP bytes and decodes them (`src/common/clipboarddataguard.cpp:261`). This is not a PNG-byte passthrough capture path.

Default capture normalization creates an internal map, not an OS clipboard rewrite. `MainWindow::setClipboardData` only updates retained application data/menu/tray (`src/gui/mainwindow.cpp:1658`). Actual OS writes are separate `DummyClipboard::setData` calls (`src/platform/dummy/dummyclipboard.cpp:52`). Custom scripts can intentionally perform writes.

### Persistence, display and restoration

Default `onClipboardChanged` saves into the history model (`src/scriptable/scriptable.cpp:2224`). `ClipboardItem` retains a MIME map with Qt implicit sharing (`src/item/clipboarditem.cpp:36,144`), not the capture's local QImage.

`ClipboardBrowser::saveItems` reaches `serializeData` (`src/gui/clipboardbrowser.cpp:1747`; `src/item/serialize.cpp:590`). Default new-item persistence is delayed five minutes (`src/common/appconfig.h:388`); MIME payloads over 1024 bytes are stored in separate files (`src/common/appconfig.h:42`; `src/item/serialize.cpp:383`). Loading large payloads creates lazy `DataFile` references, read by `QFile::readAll` on demand (`src/item/serialize.cpp:73,250,473`). Saving does not immediately replace the current model's byte arrays with file references.

`createMimeData` decodes an image and also adds encoded MIME bytes (`src/common/common.cpp:89,273`). `DummyClipboard::setData` passes ownership of the resulting QMimeData to QClipboard. `MainWindow::setClipboard` also starts a separate clipboard provider process (`src/gui/mainwindow.cpp:3804`; `src/scriptable/scriptable.cpp:3247`), so process-local ownership does not imply one physical copy across the application.

The image plugin fully decodes before scaling its list image, default 320x240 (`plugins/itemimage/itemimage.cpp:192,236`). Capture limits include a default 100 MiB per-MIME limit and a 4096-per-dimension encoding gate, but those checks follow data acquisition/decoding (`src/common/clipboarddataguard.cpp:112,203,267`; `src/common/common.cpp:82,190`). They are not pre-decode process-memory budgets.

## Ditto

### Preserve representations instead of canonicalizing every image

`WM_CLIPBOARDUPDATE -> CClipboardViewer -> CCopyThread::OnClipboardChange -> CClip::LoadFromClipboard` is the ordinary capture chain (`src/ClipboardViewer.cpp:240,401`; `src/CopyThread.cpp:54`; `src/Clip.cpp:349`).

Default formats include CF_DIB and PNG but not CF_DIBV5 (`src/CP_Main.cpp:663`). `CClip::LoadFromClipboard` gets each available format with `GetGlobalData` and transfers the returned handle into `m_Formats` (`src/Clip.cpp:490`). It does not explicitly decode PNG to manufacture a DIB/DIBV5 pair or republish canonical image formats into the system clipboard. OLE/source delayed rendering during a read is distinct from an application-initiated rewrite.

### Storage and native ownership

`CClip::AddToDataTable` writes each representation to a SQLite BLOB without image conversion (`src/Clip.cpp:1056`). SQLite binding uses SQLITE_TRANSIENT (`src/sqlite/CppSQLite3.cpp:619`), so database insertion can overlap a full BLOB copy with the capture HGLOBAL. Reading records creates new HGLOBAL copies (`src/Clip.cpp:1599,1633`; `src/Misc.cpp:312`).

Ordinary capture owners survive until the save list is deleted; `CClipFormat::~CClipFormat -> Free -> GlobalFree` releases untransferred native data (`src/MainFrmThread.cpp:172`; `src/Clip.cpp:139,243,303,2124`). Auto-send can transfer the same owner to a later sending queue instead.

History paste uses `COleClipSource::PutFormatOnClipboard -> CacheGlobalData`, then clears the local handle because OLE owns it (`src/OleClipSource.cpp:1262,1309`). `CProcessPaste::DoPaste` publishes the OLE data source (`src/ProcessPaste.cpp:25`). That ownership can outlive the function while its data remains on the clipboard.

### Display and limits

Image display loads DIB, falling back to PNG, decodes and scales it, then releases the large DB-loaded data before caching a small DIB (`src/QPasteWndThread.cpp:348`; `src/ClipFormatQListCtrl.cpp:18,44`). Decoding can still overlap a full input stream and native image (`src/ImageHelper.h:9,29`).

The normal thumbnail trim path reduces a cache above 50 entries toward 30 (`src/QPasteWndThread.cpp:247`). It is not an unconditional bound: PNG fallback changes m_cfType, while the trim trigger checks CF_DIB only (`:353,423`); the conversion does not reset the format type (`src/ClipFormatQListCtrl.cpp:18`). Repeated PNG-only loads can bypass this trigger.

`MaxClipSizeInBytes` defaults to zero, meaning unlimited (`src/Options.cpp:1705`). When configured, it is checked after obtaining each format, not against pre-decode pixels or combined representations (`src/Clip.cpp:520,534`).

## EcoPaste

### PNG capture fast path

`ClipboardChangeHandler::on_clipboard_change` reads a payload, constructs a file-backed item, and moves only item metadata into asynchronous persistence (`src-tauri/src/clipboard/watcher.rs:261,299,311,337`).

`ClipboardReader::read_image` first calls `get_buffer("PNG")` on Windows. Valid PNG dimensions are parsed from IHDR; the existing encoded bytes become ImagePayload without decoding/re-encoding (`src-tauri/src/clipboard/read.rs:123,157,164`). If unavailable or invalid, it calls the library's get_image and encodes PNG (`:135`). The PNG fallback therefore still has full-image allocation and an encoded-buffer copy.

`ImageStore::store` writes PNG bytes to an original-image file; the stored item carries its file name and dimensions (`src-tauri/src/clipboard/storage.rs:85`; `src-tauri/src/clipboard/ingest.rs:260`). The watcher does not move ImagePayload into the async task, so its owned byte vector ends with the callback. ImageStore retains the root path, not a decoded-image map.

`ensure_thumbnail` reads and decodes the original only when a thumbnail is requested; the longest thumbnail edge is 300 pixels and the result is cached on disk (`src-tauri/src/clipboard/storage.rs:28,105,215`). This avoids thumbnail generation on ordinary copy but does not avoid full decoding when first requested.

The encoded size limit is applied during item construction, after reading the payload (`src-tauri/src/clipboard/ingest.rs:264`). It must not be described as a pre-decode pixel budget.

### Windows dependency and explicit history writeback

`write_image` reads the saved PNG, calls RustImageData::from_bytes, then set_image (`src-tauri/src/clipboard/write.rs:97`). The lockfile pins clipboard-rs 0.3.5 and clipboard-win 5.4.1 (`src-tauri/Cargo.lock:779,795`).

In clipboard-rs 0.3.5:

- `src/common.rs:184`: from_bytes decodes via image::load_from_memory.
- `src/common.rs:285,291`: to_png/to_bitmap encode PNG and BMP buffers.
- `src/platform/win.rs:379`: set_image empties the clipboard, writes PNG, encodes BMP and calls set_bitmap_inner.
- `src/platform/win.rs:673`: set_bitmap_inner calls CreateDIBitmap and publishes CF_BITMAP, not an explicit application-built CF_DIB/CF_DIBV5 pair.
- `src/platform/win.rs:725`: failed publication deletes the bitmap; success transfers it to Windows. DeviceContext's Drop releases its DC (`:733`).

Thus EcoPaste moves expensive native writeback outside ordinary capture, but explicit history copy/paste still has decoded and encoded full-image representations.

## Implications for NxTools.Next

Legacy source verified2026-11-27: `D:\Code\NxTools\Services\ClipboardCaptureService.cs:95` obtains the clipboard bitmap, then prefers native image bytes before its encoder fallback. `Services\ClipboardNativeFormatService.cs:1153` recognizes both `PNG` and `image/png`, prefers their original bytes, and otherwise wraps existing DIB data as BMP. Next retains its PNG storage and capture-time canonical compatibility contract; raw DIB-as-BMP storage is not part of this optimization.

Current allocation seam: `repo:csharp/NxTools.PlatformHost/Windows/ClipboardImageCompatibility.cs#TryCreateCanonicalBitmapFormats`. The canonical converter allocates the required DIBV5 and DIB outputs in the capture's `repo:csharp/NxTools.PlatformHost/Windows/ClipboardNativeBuffers.cs` owner, copies locked bitmap rows into DIBV5 and copies its pixel region into DIB. No managed full-size array is created. `repo:csharp/NxTools.PlatformHost/Windows/NativeClipboardFormats.cs#TryRewriteWithImageFallbacks` still invokes conversion at the original compatibility boundary.

### Native payload ownership

An installed0.7.5 PlatformHost observed on2026-11-28 held a 53MiB LOH made of eleven unreachable `byte[]` objects: 1381x1132 DIBV5/DIB pairs and their PNG snapshots from earlier captures. The live managed heap was3MiB; one full collection reduced the GC heap from62MiB to3.6MiB. These were not leaked references. An idle process allocates too little to trigger the Gen2 collection that reclaims LOH objects, so the committed pages remained in the private working set.

`ClipboardNativeBuffers` removes that retention class. The format snapshot, any staged PNG re-read and both canonical bitmaps are allocated natively by the capture owner. The publication tail frees them right after staging, on every terminal outcome. History writeback uses a call-scoped owner. Large native blocks return to Windows when freed instead of waiting for a GC.

The [established clipboard contract](clipboard.md#nxtoolsnext-implementation-map) records capture-time correction for PixPin/private OLE and browser image metadata, canonical PNG/DIB/DIBV5, and direct external paste compatibility. None of the three projects implements that exact behavior boundary. Removing capture-time correction or silently moving all conversion to history paste would change product behavior, not merely optimize memory.

### PNG capture and canonical allocation

`repo:csharp/NxTools.PlatformHost/Windows/ClipboardImageEncoding.cs#TryGetNativePng` accepts captured PNG/image/png bytes after the existing pixel/encoded-byte budgets and codec validation. `repo:csharp/NxTools.PlatformHost/Windows/WindowsPlatformAdapter.EventWindow.cs#ReadClipboardContent` stages those original bytes instead of calling the native Image API and PNG encoder again. File promotion keeps its original precedence. Invalid PNG falls back to the existing native-image path; a known budget rejection preserves independent content without materializing another bitmap.

The captured PNG snapshot buffer is also reused for the same capture's compatibility rewrite, avoiding a second staging-file read. It is not added to a global cache or pool. Capture-owned paths, downstream file handoff and publication-tail pause epochs remain unchanged; the existing completion diagnostic records image_png_reused as a boolean.

This path preserves GDI+ full validation; unlike EcoPaste's header-only fast path it is not zero-decode. Thumbnails, retained-window previews, Rust history storage and explicit paste ownership are unchanged.

`repo:csharp/NxTools.PlatformHost.Tests/ClipboardImageAllocationTests.cs` covers actual capture byte identity, native-reader/encoder bypass, invalid PNG fallback, exact byte/pixel budgets, write/read/queue failures, pause/stop retirement, canonical pixels/headers, thread-local allocation and native payload lifetime. For a synthetic1024x1024 PNG, the warmed canonical conversion allocates480 managed bytes; the8,388,608 output pixel bytes live in native buffers (the earlier managed-array converter allocated8,389,240 managed bytes, and the three-array baseline12,583,568). The lifetime fixture asserts that a native snapshot stays readable while its publication is pending and is freed after accepted, full-queue, stop and post-read-failure outcomes. These fixtures measure managed allocation and ownership, not native codec memory or installed working set. No forced collection is used.

Verification: C# test-host build passes with zero warnings/errors. The48explicitly selected clipboard fixtures pass with no skips, including the10allocation/PNG/native-lifetime fixtures. Pure-image PixPin/browser cases exclusively hold the staged PNG while executing the original compatibility branch with injected native publication and owned fallback storage; they assert original array identity, canonical format output and independent fallback lifetime. Spec navigation/contracts and fixture-only selection gates pass.

## Limitations and known issues

- Reference projects were source-inspected only, including EcoPaste's locked clipboard dependencies. No reference product was built, launched or benchmarked. NxTools validation uses isolated fixtures; actual clipboard, installed memory and Release acceptance remain separate.
- CopyQ's actual Qt Windows clipboard backend is not included in the checkout. Its exact DIB/OLE buffers and native release timing remain outside this source review.
- Ditto's thumbnail trim trigger has the PNG-only gap described above. Its special snapshot Restore also clears a local HGLOBAL without checking SetClipboardData success (`src/ClipboardSaveRestore.cpp:61,77`); a failed publication can lose that owner's handle. These are not evidence that its ordinary capture leaks, and are not patterns to copy.
- No reviewed application image path was found calling working-set trimming as its normal post-capture release mechanism. Native frees or Rust drops still do not guarantee immediate process working-set reduction.
- The projects have different capture and compatibility guarantees. Their stars, implementation language and storage representation do not establish a memory ranking.
- The full C# fixture attempt selected917cases and stopped after23passes/1failure, leaving893not run. The existing `repo:csharp/NxTools.PlatformHost.Tests/ProcessWindowPickTests.cs#ActualPipeRouteAndReader` invokes ForwardEventsAsync with5arguments while the HEAD method in `repo:csharp/NxTools.PlatformHost/Protocol/PlatformPipeClient.cs` requires7. Both files are unchanged by this optimization. The focused38-case clipboard result above is independent of that full-suite blocker.
