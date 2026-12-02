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
