# Windows Display Color Temperature APIs & Fullscreen Reuse Research

## 1. Windows Color Temperature Engine Comparison

| Aspect | `MagSetFullscreenColorEffect` (Magnification API, `Magnification.dll`) | `SetDeviceGammaRamp` (GDI, `gdi32.dll`) | Windows Night Light (CloudStore registry) |
| --- | --- | --- | --- |
| Official public Win32 API | Yes (documented since Windows 8) | Yes (legacy GDI, discouraged on modern WDDM/HDR) | **No** (undocumented binary registry blob) |
| Full `2000 K – 6500 K` range without registry hacks | **Yes** (5×5 `MAGCOLOREFFECT` diagonal matrix `diag(r, g, b, 1, 1)`) | **No** — stock Windows rejects/clamps extreme ramps below ~3400 K unless HKLM `GdiIcmGammaRange=256` is modified + rebooted | System-managed only |
| Multi-monitor coverage | Global across virtual desktop automatically | Per-monitor via `EnumDisplayDevices` + `CreateDC` | Global |
| Modern Windows 10/11 & ACM/HDR behavior | Operates at DWM composition level; avoids GDI driver clamp heuristics | Frequently ignored or clipped on WDDM / HDR / Auto Color Management | Native |
| Thread & lifecycle constraints | Strict same-thread rule: `MagInitialize`, every `MagSetFullscreenColorEffect`, and `MagUninitialize` must run on one dedicated thread; always reset to identity before `MagUninitialize` | Must snapshot `GetDeviceGammaRamp` per device before first write and restore on disable/exit | N/A |
| Fullscreen games | Exclusive fullscreen bypasses DWM; borderless windowed receives matrix (auto-pause restores identity during both!) | Often overwritten by exclusive fullscreen games | Native |

### Decision
- **Primary backend**: `MagnificationDisplayColorBackend` (`MagInitialize` / `MagSetFullscreenColorEffect` / `MagUninitialize`) hosted on a single dedicated STA thread (`BlueLightFilterWorker`) with no forced CPU affinity mask.
- **Fallback backend**: `GdiGammaDisplayColorBackend` (`EnumDisplayDevicesW` + `CreateDCW` + `GetDeviceGammaRamp` / `SetDeviceGammaRamp`) engaged automatically only if Magnification initialization or application fails, capturing original per-display ramps before first write and restoring them on disable/exit.
- **Testability**: Both implement `IDisplayColorBackend` so `NxTools.PlatformHost.Tests --fixtures` exercises state transitions, fallback, smoothing, fullscreen suppression, and disconnect restoration with zero live display mutation.
- **Clean restoration**: Always reset to identity (`6500 K`) and uninitialize/restore on disable, pause, fullscreen suppression, IPC disconnect (`BlueLightFilterSession.Stop()` / `DisposeAsync()`), and `AppDomain.CurrentDomain.ProcessExit`.
- **System change resilience**: Re-apply active color state on `WM_DISPLAYCHANGE`, `WM_POWERBROADCAST` (resume), and `WM_WTSSESSION_CHANGE` (unlock) via a hidden message-only/top-level helper window on the dedicated STA thread (so we don't bloat `EventWindow.cs` and keep Magnification calls on the exact same thread!).

## 2. Kelvin to RGB Multiplier Curve

Using Tanner Helland's blackbody approximation evaluated for `kelvin` in `[2000, 6500]` (normalized so `6500 K` maps cleanly to `(1.0, 1.0, 1.0)`):
- `t = kelvin / 100.0` (so `t` in `[20.0, 65.0]`)
- `r = 1.0` (since `t <= 66`)
- `g_raw = clamp((99.4708025861 * ln(t) - 161.1195681661) / 255.0, 0.0, 1.0)`
- `b_raw = clamp((138.5177312231 * ln(t - 10.0) - 305.0447927307) / 255.0, 0.0, 1.0)` (for `t > 19.0`)
- Normalize by the `6500 K` values (`g_6500`, `b_6500`) so `6500 K` is guaranteed exact identity `(1.0, 1.0, 1.0)` with zero tint at standard daylight, while `3600 K` ≈ `(1.00, 0.78, 0.56)` and `2000 K` ≈ `(1.00, 0.54, 0.14)`.
- Both Rust (for unit-tested display preview/status parity) and C# (or C# receives target `kelvin` and computes exact RGB matrix/LUT) share the identical deterministic formula — better yet, Rust computes and validates `kelvin` (and schedule/transition interpolation), or sends target `(kelvin, transition_ms)` so C# interpolates smoothly on the STA worker without flooding IPC with per-frame messages!

## 3. Existing PlatformHost Fullscreen Detection Reuse

`csharp/NxTools.PlatformHost/Windows/QuickLaunchSummonGate.cs` already provides:
- `QuickLaunchSummonGate.QueryWindowsFullscreenState()` (combines `SHQueryUserNotificationState` + foreground root HWND bounds vs monitor bounds)
- `QuickLaunchSummonGate.Classify(observation)` returning `(FullscreenSuppressionKind Kind, string Reason)` distinguishing `None`, `ExclusiveD3d`, and `Borderless`.

`BlueLightFilterCoordinator` can reuse `QuickLaunchSummonGate.QueryWindowsFullscreenState()` + `Classify(...)` on a bounded 500ms timer **only while the filter is enabled, unpaused, and `suppress_in_fullscreen` is true** (zero timer or API polling when disabled or paused!).
