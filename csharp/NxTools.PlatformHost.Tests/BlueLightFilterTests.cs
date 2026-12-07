using NxTools.PlatformHost.Diagnostics;
using NxTools.PlatformHost.Protocol;
using NxTools.PlatformHost.Windows.BlueLightFilter;

namespace NxTools.PlatformHost.Tests;

internal static class BlueLightFilterTests
{
    private sealed class FakeDisplayBackend(string kind) : IDisplayColorBackend
    {
        public string BackendKind { get; } = kind;
        public List<int> AppliedKelvins { get; } = [];
        public int ResetCount { get; private set; }
        public DisplayColorResult NextApplyResult { get; set; } = DisplayColorResult.Ok();
        public DisplayColorResult NextResetResult { get; set; } = DisplayColorResult.Ok();

        public DisplayColorResult Apply(int kelvin)
        {
            if (!NextApplyResult.Succeeded)
            {
                return NextApplyResult;
            }
            AppliedKelvins.Add(kelvin);
            return DisplayColorResult.Ok();
        }

        public DisplayColorResult Reset()
        {
            ResetCount++;
            return NextResetResult;
        }
    }

    private sealed class CapturingLog : IPlatformLog
    {
        public List<(string Level, string EventName, Guid? CorrelationId, IReadOnlyDictionary<string, object?>? Fields)> Entries { get; } = [];

        public void Write(
            string level,
            string eventName,
            Guid? correlationId = null,
            IReadOnlyDictionary<string, object?>? fields = null) =>
            Entries.Add((level, eventName, correlationId, fields));

        public void Dispose() { }
    }

    public static Task StrictWireAndColorTemperatureMath()
    {
        var valid = ProtocolEnvelope.Create("platform_command", new
        {
            Command = BlueLightFilterContract.Command,
            Data = new
            {
                Action = "apply",
                Active = true,
                Kelvin = 3600,
                TransitionMs = 400,
                SuppressInFullscreen = true
            }
        });

        var parsed = BlueLightFilterContract.ParseCommand(valid);
        Assert(parsed.Active && parsed.Kelvin == 3600 && parsed.TransitionMs == 400 && parsed.SuppressInFullscreen,
            "valid apply command parses cleanly");

        // Reject unknown field.
        var unknown = ProtocolEnvelope.Create("platform_command", new
        {
            Command = BlueLightFilterContract.Command,
            Data = new
            {
                Action = "apply",
                Active = true,
                Kelvin = 3600,
                TransitionMs = 0,
                SuppressInFullscreen = true,
                Unexpected = 1
            }
        });
        ExpectInvalid(() => BlueLightFilterContract.ParseCommand(unknown), "unknown field must be rejected");

        // Reject out-of-range Kelvin and transition_ms.
        var badKelvin = ProtocolEnvelope.Create("platform_command", new
        {
            Command = BlueLightFilterContract.Command,
            Data = new { Action = "apply", Active = true, Kelvin = 1200, TransitionMs = 0, SuppressInFullscreen = true }
        });
        ExpectInvalid(() => BlueLightFilterContract.ParseCommand(badKelvin), "kelvin below 2000 must be rejected");

        var badTransition = ProtocolEnvelope.Create("platform_command", new
        {
            Command = BlueLightFilterContract.Command,
            Data = new { Action = "apply", Active = true, Kelvin = 3600, TransitionMs = 9000, SuppressInFullscreen = true }
        });
        ExpectInvalid(() => BlueLightFilterContract.ParseCommand(badTransition), "transition > 5000ms must be rejected");

        // Color math invariants: 6500 K is exact identity; warmer temperatures lower green and blue monotonically.
        var identity = ColorTemperatureMath.ComputeRgbMultipliers(6500);
        Assert(identity is { R: 1f, G: 1f, B: 1f }, "6500 K must be exact RGB identity");

        var warm3600 = ColorTemperatureMath.ComputeRgbMultipliers(3600);
        var warm2000 = ColorTemperatureMath.ComputeRgbMultipliers(2000);
        Assert(warm3600.R == 1f && warm3600.G < 1f && warm3600.G > warm2000.G, "green decreases monotonically at warmer K");
        Assert(warm3600.B < warm3600.G && warm3600.B > warm2000.B && warm2000.B > 0f, "blue decreases strongly at warmer K");

        var matrix = ColorTemperatureMath.BuildMagnificationMatrix(3600);
        Assert(matrix.Length == 25 && matrix[0] == warm3600.R && matrix[6] == warm3600.G && matrix[12] == warm3600.B && matrix[18] == 1f && matrix[24] == 1f,
            "magnification matrix populates diagonal correctly");

        var ramp = ColorTemperatureMath.BuildGammaRamp(6500);
        Assert(ramp.Length == 768 && ramp[0] == 0 && ramp[255] == 65535 && ramp[511] == 65535 && ramp[767] == 65535,
            "identity gamma ramp preserves full 0..65535 linear range");
        return Task.CompletedTask;
    }

    public static Task SmoothTransitionAndBackendFallbackWithRestore()
    {
        var primary = new FakeDisplayBackend("magnification")
        {
            NextApplyResult = DisplayColorResult.Fail("mag_initialize_failed", 5)
        };
        var fallback = new FakeDisplayBackend("gdi_gamma");
        var events = new List<BlueLightFilterEventPayload>();
        var log = new CapturingLog();

        var engine = new BlueLightFilterEngine(
            primary,
            fallback,
            () => FullscreenProbeResult.None,
            (payload, _) => events.Add(payload),
            log);

        var corr = Guid.NewGuid();
        var res = engine.ApplyCommand(new BlueLightFilterApplyRequest(true, 3500, 300, true), corr, nowMs: 1000);
        Assert(res.Success, "fallback to GDI must succeed when Magnification fails");
        Assert(primary.ResetCount == 1, "failed primary must be reset before fallback");
        Assert(engine.IsTransitioning, "positive transition_ms enters smoothing");
        Assert(events.Count == 1 && events[0].Backend == "gdi_gamma" && events[0].Reason == "magnification_fallback_gdi",
            "fallback backend and reason are surfaced in event");
        Assert(log.Entries.Any(e => e.EventName == "blue_light.backend.fallback"), "fallback diagnostic emitted");

        // Intermediate tick interpolates without adding per-frame logs.
        var logCountBeforeTicks = log.Entries.Count;
        engine.TickTransition(1150);
        Assert(engine.IsTransitioning, "midpoint still transitioning");
        engine.TickTransition(1300);
        Assert(!engine.IsTransitioning, "transition completes at duration");
        Assert(fallback.AppliedKelvins[^1] == 3500, "final applied kelvin matches target");
        Assert(log.Entries.Count == logCountBeforeTicks, "transition ticks must not emit per-frame logs");

        // Re-apply after display change preserves current warmth.
        var countBeforeDisplay = fallback.AppliedKelvins.Count;
        engine.HandleSystemDisplayEvent("display_change");
        Assert(fallback.AppliedKelvins.Count == countBeforeDisplay + 1 && fallback.AppliedKelvins[^1] == 3500,
            "display_change re-applies active kelvin");

        // Disable resets fallback backend cleanly and clears fallback latch so primary can be retried next enable.
        var disableRes = engine.ApplyCommand(BlueLightFilterApplyRequest.Inactive, Guid.NewGuid(), nowMs: 2000);
        Assert(disableRes.Success && fallback.ResetCount == 1, "disable resets active backend");
        Assert(!engine.NeedsFullscreenPolling && !engine.IsEffectApplied, "inactive engine stops polling");
        Assert(events[^1].State == "inactive" && events[^1].AppliedKelvin == 6500, "inactive event emitted");

        primary.NextApplyResult = DisplayColorResult.Ok();
        var reenableRes = engine.ApplyCommand(new BlueLightFilterApplyRequest(true, 4000, 0, true), Guid.NewGuid(), nowMs: 3000);
        Assert(reenableRes.Success && primary.AppliedKelvins.Count == 1 && primary.AppliedKelvins[0] == 4000,
            "re-enabling tries primary backend again");
        return Task.CompletedTask;
    }

    public static Task FullscreenAutoPauseSuppressesAndRestoresCleanly()
    {
        var primary = new FakeDisplayBackend("magnification");
        var fallback = new FakeDisplayBackend("gdi_gamma");
        var isFullscreen = false;
        var events = new List<BlueLightFilterEventPayload>();
        var log = new CapturingLog();

        var engine = new BlueLightFilterEngine(
            primary,
            fallback,
            () => isFullscreen
                ? new FullscreenProbeResult(true, "fullscreen_borderless")
                : FullscreenProbeResult.None,
            (payload, _) => events.Add(payload),
            log);

        var res = engine.ApplyCommand(new BlueLightFilterApplyRequest(true, 3200, 0, true), Guid.NewGuid(), nowMs: 100);
        Assert(res.Success && primary.AppliedKelvins[^1] == 3200 && engine.NeedsFullscreenPolling,
            "active filter starts with fullscreen polling enabled");

        // Enter fullscreen -> resets display and emits paused_fullscreen.
        isFullscreen = true;
        engine.PollFullscreen(600);
        Assert(primary.ResetCount == 1, "entering fullscreen resets active display backend");
        Assert(events[^1].State == "paused_fullscreen" && events[^1].FullscreenSuppressed && events[^1].AppliedKelvin == 6500,
            "paused_fullscreen event emitted");

        // Repeated poll in fullscreen emits no duplicate event.
        var countBeforeRepeat = events.Count;
        engine.PollFullscreen(1100);
        Assert(events.Count == countBeforeRepeat, "steady fullscreen must not spam events");

        // Display change while fullscreen-suppressed must NOT tint the fullscreen app.
        var appliesWhileSuppressed = primary.AppliedKelvins.Count;
        engine.HandleSystemDisplayEvent("display_change");
        Assert(primary.AppliedKelvins.Count == appliesWhileSuppressed, "display change does not apply tint while suppressed");

        // Leave fullscreen -> resumes smoothly and reaches 3200 K.
        isFullscreen = false;
        engine.PollFullscreen(1600);
        engine.TickTransition(2000);
        Assert(events[^1].State == "applied" && !events[^1].FullscreenSuppressed && primary.AppliedKelvins[^1] == 3200,
            "leaving fullscreen restores target warmth");
        return Task.CompletedTask;
    }

    public static async Task CoordinatorWorkerThreadRestoresOnStopAndSkipsStartupWhenInactive()
    {
        var primary = new FakeDisplayBackend("magnification");
        var fallback = new FakeDisplayBackend("gdi_gamma");
        var primaryCreated = 0;
        var events = new List<BlueLightFilterEventPayload>();
        var log = new CapturingLog();

        using var coordinator = new BlueLightFilterCoordinator(
            () => { Interlocked.Increment(ref primaryCreated); return primary; },
            () => fallback,
            () => FullscreenProbeResult.None,
            (payload, _) => { lock (events) events.Add(payload); },
            log);

        // Inactive command before activation is a zero-thread no-op.
        var noop = await coordinator.ApplyAsync(BlueLightFilterApplyRequest.Inactive, Guid.NewGuid(), CancellationToken.None);
        Assert(noop.Success && Volatile.Read(ref primaryCreated) == 0, "inactive command must not spawn worker");

        var applied = await coordinator.ApplyAsync(
            new BlueLightFilterApplyRequest(true, 3400, 0, false),
            Guid.NewGuid(),
            CancellationToken.None);
        Assert(applied.Success && Volatile.Read(ref primaryCreated) == 1 && primary.AppliedKelvins.Contains(3400),
            "active command initializes dedicated STA worker and applies kelvin");

        // Stop must synchronously reset backend on the same STA thread before returning.
        coordinator.Stop("disconnect");
        Assert(primary.ResetCount >= 1, "Stop must restore display backend before exiting worker thread");

        var afterStop = await coordinator.ApplyAsync(
            new BlueLightFilterApplyRequest(true, 3000, 0, false),
            Guid.NewGuid(),
            CancellationToken.None);
        Assert(!afterStop.Success, "commands after Stop must be rejected");
    }

    private sealed class FakeGdiDisplayApi : IGdiDisplayApi
    {
        private readonly Dictionary<string, ushort[]> _hardwareRamps = new(StringComparer.OrdinalIgnoreCase);
        private readonly Dictionary<IntPtr, string> _openDcs = new();
        private long _nextHandle = 100;

        public List<string> ActiveDevices { get; set; } = [];
        public HashSet<string> FailingSetDevices { get; } = new(StringComparer.OrdinalIgnoreCase);
        public int GetRampCalls { get; private set; }
        public List<(string Device, ushort[] Ramp)> SetCalls { get; } = [];

        public void SetHardwareRamp(string deviceName, ushort[] ramp) =>
            _hardwareRamps[deviceName] = (ushort[])ramp.Clone();

        public ushort[] GetHardwareRamp(string deviceName) =>
            (ushort[])_hardwareRamps[deviceName].Clone();

        public IReadOnlyList<string> EnumerateActiveDisplayDevices() => ActiveDevices.ToArray();

        public IntPtr CreateDisplayDc(string deviceName, out int lastError)
        {
            if (!ActiveDevices.Contains(deviceName, StringComparer.OrdinalIgnoreCase))
            {
                lastError = 87; // ERROR_INVALID_PARAMETER for unplugged monitor
                return IntPtr.Zero;
            }

            var handle = new IntPtr(Interlocked.Increment(ref _nextHandle));
            _openDcs[handle] = deviceName;
            lastError = 0;
            return handle;
        }

        public void DeleteDc(IntPtr hdc) => _openDcs.Remove(hdc);

        public bool GetDeviceGammaRamp(IntPtr hdc, ushort[] ramp)
        {
            GetRampCalls++;
            if (!_openDcs.TryGetValue(hdc, out var device) || !_hardwareRamps.TryGetValue(device, out var hw))
            {
                return false;
            }
            Array.Copy(hw, ramp, Math.Min(hw.Length, ramp.Length));
            return true;
        }

        public bool SetDeviceGammaRamp(IntPtr hdc, ushort[] ramp, out int lastError)
        {
            if (!_openDcs.TryGetValue(hdc, out var device))
            {
                lastError = 6;
                return false;
            }
            if (FailingSetDevices.Contains(device))
            {
                lastError = 87;
                return false;
            }
            var copy = (ushort[])ramp.Clone();
            _hardwareRamps[device] = copy;
            SetCalls.Add((device, copy));
            lastError = 0;
            return true;
        }
    }

    public static Task GdiBaselinePersistenceCrashRecoveryUnpluggedResetAndPowerResume()
    {
        var tempDir = Path.Combine(Path.GetTempPath(), $"nxtools-blf-test-{Guid.NewGuid():N}");
        Directory.CreateDirectory(tempDir);
        var baselinePath = Path.Combine(tempDir, "blue-light-gdi-baseline.json");
        try
        {
            // Custom non-identity calibrated baseline on two monitors so we can distinguish true baseline from tinted ramp.
            var orig1 = ColorTemperatureMath.BuildGammaRamp(6500);
            orig1[128] = 31000;
            var orig2 = ColorTemperatureMath.BuildGammaRamp(6500);
            orig2[200] = 49000;

            var api = new FakeGdiDisplayApi
            {
                ActiveDevices = [@"\\.\DISPLAY1", @"\\.\DISPLAY2"]
            };
            api.SetHardwareRamp(@"\\.\DISPLAY1", orig1);
            api.SetHardwareRamp(@"\\.\DISPLAY2", orig2);

            // First session applies warm tint -> persists untinted baseline atomically before writing gamma.
            var firstBackend = new GdiGammaDisplayColorBackend(api, baselinePath);
            var apply1 = firstBackend.Apply(3200);
            Assert(apply1.Succeeded, "first GDI apply succeeds");
            Assert(File.Exists(baselinePath), "baseline file must be persisted on first GDI write");
            var tinted1 = api.GetHardwareRamp(@"\\.\DISPLAY1");
            Assert(!tinted1.SequenceEqual(orig1), "hardware ramp was tinted");

            // Simulate process crash (no Reset called) and restart with a fresh backend instance.
            var getCallsBeforeRestart = api.GetRampCalls;
            var restartedBackend = new GdiGammaDisplayColorBackend(api, baselinePath);
            var applyAfterCrash = restartedBackend.Apply(4000);
            Assert(applyAfterCrash.Succeeded, "restarted GDI apply succeeds");
            Assert(api.GetRampCalls == getCallsBeforeRestart,
                "restarted backend must reuse persisted untinted baseline instead of re-capturing tinted hardware ramp");
            var expected4000 = ColorTemperatureMath.BuildGammaRamp(4000, orig1);
            Assert(api.GetHardwareRamp(@"\\.\DISPLAY1").SequenceEqual(expected4000),
                "restarted apply must compute 4000K from original pre-crash baseline");

            // Unplug secondary display before Reset -> Reset must restore DISPLAY1 and skip offline DISPLAY2 without error.
            api.ActiveDevices = [@"\\.\DISPLAY1"];
            var resetResult = restartedBackend.Reset();
            Assert(resetResult.Succeeded, $"unplugged display must not fail Reset (got {resetResult.FailureReason})");
            Assert(api.GetHardwareRamp(@"\\.\DISPLAY1").SequenceEqual(orig1),
                "online display must be restored to true pre-crash original baseline");
            Assert(!File.Exists(baselinePath), "clean Reset must delete persisted baseline file");

            // Verify power_resume publishes event immediately without re-applying stale pre-sleep Kelvin.
            var primary = new FakeDisplayBackend("magnification");
            var fallback = new FakeDisplayBackend("gdi_gamma");
            var events = new List<BlueLightFilterEventPayload>();
            var log = new CapturingLog();
            var engine = new BlueLightFilterEngine(
                primary,
                fallback,
                () => FullscreenProbeResult.None,
                (payload, _) => events.Add(payload),
                log);

            var applied = engine.ApplyCommand(new BlueLightFilterApplyRequest(true, 3200, 300, true), Guid.NewGuid(), 1000);
            Assert(applied.Success && engine.IsTransitioning, "active command starts transition");
            var appliesBeforeWake = primary.AppliedKelvins.Count;
            events.Clear();

            engine.HandleSystemDisplayEvent("power_resume");
            Assert(!engine.IsTransitioning, "power_resume must cancel stale pre-sleep transition");
            Assert(primary.AppliedKelvins.Count == appliesBeforeWake,
                "power_resume must notify Rust instead of re-applying stale pre-sleep Kelvin");
            Assert(events.Count == 1 && events[0].Reason == "power_resume",
                "first power_resume emits wake event to Rust");

            engine.HandleSystemDisplayEvent("power_resume");
            Assert(events.Count == 2 && events[1].Reason == "power_resume",
                "subsequent power_resume must not be suppressed by steady-state event deduplication");

            HdrSetGammaFailureRollsBackBaselineAndResetSucceeds(tempDir);
            PowerResumeAfterPreSleepFailureDoesNotReportAppliedOrSwallowRetry();
            return Task.CompletedTask;
        }
        finally
        {
            try { Directory.Delete(tempDir, recursive: true); } catch { }
        }
    }

    private static void HdrSetGammaFailureRollsBackBaselineAndResetSucceeds(string tempDir)
    {
        // 1. Single HDR display where SetDeviceGammaRamp returns false must roll back newly captured
        //    baseline and delete baseline file so Reset() never fails with gdi_restore_gamma_ramp_failed.
        var hdrOnlyBaselinePath = Path.Combine(tempDir, "hdr-only-baseline.json");
        var hdrApi = new FakeGdiDisplayApi
        {
            ActiveDevices = [@"\\.\DISPLAY_HDR"]
        };
        hdrApi.SetHardwareRamp(@"\\.\DISPLAY_HDR", ColorTemperatureMath.BuildGammaRamp(6500));
        hdrApi.FailingSetDevices.Add(@"\\.\DISPLAY_HDR");

        var hdrBackend = new GdiGammaDisplayColorBackend(hdrApi, hdrOnlyBaselinePath);
        var hdrApply = hdrBackend.Apply(3200);
        Assert(!hdrApply.Succeeded && hdrApply.FailureReason == "gdi_set_gamma_ramp_failed",
            "HDR-only SetDeviceGammaRamp failure returns gdi_set_gamma_ramp_failed");
        Assert(!File.Exists(hdrOnlyBaselinePath) && !GdiGammaDisplayColorBackend.HasPersistedBaseline(hdrOnlyBaselinePath),
            "HDR failure on newly captured display must delete persisted baseline file");
        var hdrReset = hdrBackend.Reset();
        Assert(hdrReset.Succeeded, $"Reset after HDR Apply failure must succeed cleanly, got {hdrReset.FailureReason}");

        // 2. Mixed SDR + HDR displays: only SDR baseline is kept and restored; HDR display is rolled back.
        var mixedBaselinePath = Path.Combine(tempDir, "mixed-sdr-hdr-baseline.json");
        var sdrOrig = ColorTemperatureMath.BuildGammaRamp(6500);
        sdrOrig[100] = 26000;
        var mixedApi = new FakeGdiDisplayApi
        {
            ActiveDevices = [@"\\.\DISPLAY_SDR", @"\\.\DISPLAY_HDR"]
        };
        mixedApi.SetHardwareRamp(@"\\.\DISPLAY_SDR", sdrOrig);
        mixedApi.SetHardwareRamp(@"\\.\DISPLAY_HDR", ColorTemperatureMath.BuildGammaRamp(6500));
        mixedApi.FailingSetDevices.Add(@"\\.\DISPLAY_HDR");

        var mixedBackend = new GdiGammaDisplayColorBackend(mixedApi, mixedBaselinePath);
        var mixedApply = mixedBackend.Apply(3400);
        Assert(mixedApply.Succeeded, "mixed SDR+HDR Apply succeeds via SDR display");
        Assert(File.Exists(mixedBaselinePath), "mixed Apply persists SDR baseline");
        var persistedJson = File.ReadAllText(mixedBaselinePath);
        Assert(persistedJson.Contains("DISPLAY_SDR", StringComparison.OrdinalIgnoreCase)
            && !persistedJson.Contains("DISPLAY_HDR", StringComparison.OrdinalIgnoreCase),
            "persisted baseline must retain SDR display and exclude failed HDR display");

        var mixedReset = mixedBackend.Reset();
        Assert(mixedReset.Succeeded, $"mixed Reset must succeed without touching rolled-back HDR display, got {mixedReset.FailureReason}");
        Assert(mixedApi.GetHardwareRamp(@"\\.\DISPLAY_SDR").SequenceEqual(sdrOrig),
            "SDR display restored to original ramp");
        Assert(!File.Exists(mixedBaselinePath), "mixed Reset deletes baseline file");
    }

    private static void PowerResumeAfterPreSleepFailureDoesNotReportAppliedOrSwallowRetry()
    {
        var primary = new FakeDisplayBackend("magnification")
        {
            NextApplyResult = DisplayColorResult.Fail("mag_failed", 5)
        };
        var fallback = new FakeDisplayBackend("gdi_gamma")
        {
            NextApplyResult = DisplayColorResult.Fail("gdi_set_gamma_ramp_failed", 87)
        };
        var events = new List<BlueLightFilterEventPayload>();
        var log = new CapturingLog();
        var engine = new BlueLightFilterEngine(
            primary,
            fallback,
            () => FullscreenProbeResult.None,
            (payload, _) => events.Add(payload),
            log);

        // Pre-sleep apply fails -> emits failed.
        var initial = engine.ApplyCommand(new BlueLightFilterApplyRequest(true, 3200, 0, true), Guid.NewGuid(), 1000);
        Assert(!initial.Success && events.Count == 1 && events[0].State == "failed",
            "pre-sleep failure emits failed event");

        // Wake up while _activeBackend is still null -> must emit "failed" (never "applied") and invalidate dedup cache.
        engine.HandleSystemDisplayEvent("power_resume");
        Assert(events.Count == 2
            && events[1].State == "failed"
            && events[1].Backend == "none"
            && events[1].AppliedKelvin == 6500
            && events[1].Reason == "power_resume",
            $"power_resume after pre-sleep failure must emit failed/none, got {events[1].State}/{events[1].Backend}");

        // Retry after wake still fails with the exact same error -> EmitIfChanged must NOT swallow it!
        var retryFail = engine.ApplyCommand(new BlueLightFilterApplyRequest(true, 3200, 0, true), Guid.NewGuid(), 2000);
        Assert(!retryFail.Success && events.Count == 3 && events[2].State == "failed",
            "post-wake failing retry must not be swallowed by EmitIfChanged");

        // Recovery retry on fallback backend succeeds -> emits applied.
        fallback.NextApplyResult = DisplayColorResult.Ok();
        var retryOk = engine.ApplyCommand(new BlueLightFilterApplyRequest(true, 3200, 0, true), Guid.NewGuid(), 3000);
        Assert(retryOk.Success && events.Count == 4 && events[3].State == "applied"
            && events[3].Backend == "gdi_gamma" && events[3].AppliedKelvin == 3200,
            "post-wake succeeding retry emits applied");
    }

    private static void ExpectInvalid(Action action, string message)
    {
        try
        {
            action();
        }
        catch (InvalidDataException)
        {
            return;
        }
        throw new InvalidOperationException($"Expected InvalidDataException: {message}");
    }

    private static void Assert(bool condition, string message)
    {
        if (!condition)
        {
            throw new InvalidOperationException($"Assertion failed: {message}");
        }
    }
}
