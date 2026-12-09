using System.Text;

namespace NxTools.PlatformHost.Windows.MouseGestures;

internal readonly record struct MouseGesturePointerTarget(
    long WindowHandle,
    long FocusWindowHandle,
    uint ProcessId,
    string ProcessName,
    uint MonitorDpi,
    CursorMonitorSnapshot? Monitor,
    bool IsFullscreen);

internal readonly record struct MouseGestureHookDecision(
    bool Swallow,
    bool ReplayTriggerClick = false,
    MouseGestureTriggerButton ReplayButton = MouseGestureTriggerButton.Right,
    int ReplayX = 0,
    int ReplayY = 0,
    MouseGestureEventPayload? Event = null)
{
    public static MouseGestureHookDecision PassThrough { get; } = new(false);
    public static MouseGestureHookDecision SwallowOnly { get; } = new(true);
}

/// <summary>
/// Deterministic 4-direction polyline gesture state machine supporting Right/Middle/X1/X2 triggers,
/// short-click preservation, coalesced live trail points, fullscreen/process exclusion passthrough,
/// and mid-gesture cancel suppression.
/// </summary>
internal sealed class MouseGestureStateMachine(uint desktopProcessId)
{
    public const int MaxPatternLength = 4;
    private const int MaxBufferedPendingPoints = 64;
    private const int TrailEmitDistancePxSq = 36; // 6 px coalescing threshold
    public static readonly nuint SyntheticClickMarker = 0x4E58_4D47;

    private enum State
    {
        Idle,
        Pending,
        Active
    }

    private MouseGestureConfigureRequest _config = MouseGestureConfigureRequest.Disabled;
    private State _state = State.Idle;
    private MouseGestureTriggerButton _activeButton = MouseGestureTriggerButton.Right;
    private bool _suppressNextTriggerUp;
    private MouseGestureTriggerButton _suppressedButton = MouseGestureTriggerButton.Right;
    private Guid _sessionId;
    private int _startX;
    private int _startY;
    private int _anchorX;
    private int _anchorY;
    private int _lastX;
    private int _lastY;
    private int _lastTrailX;
    private int _lastTrailY;
    private readonly List<MouseGesturePointPayload> _pendingPoints = new(32);
    private readonly StringBuilder _pattern = new(MaxPatternLength);
    private MouseGesturePointerTarget _target;

    public bool IsActive => _state == State.Active;
    public bool IsPending => _state == State.Pending;
    public string CurrentPattern => _pattern.ToString();

    public MouseGestureEventPayload? Configure(MouseGestureConfigureRequest config)
    {
        var buttonChanged = _config.TriggerButton != config.TriggerButton;
        _config = config;
        if (!config.Enabled || config.Paused || buttonChanged)
        {
            return Cancel(
                config.Paused ? "paused" : buttonChanged ? "reconfigured" : "disabled",
                triggerButtonStillHeld: _state != State.Idle);
        }
        return null;
    }

    public MouseGestureHookDecision OnButtonDown(
        MouseGestureTriggerButton button,
        int x,
        int y,
        nuint extraInfo,
        Func<MouseGesturePointerTarget> resolveTarget,
        bool hasModifierHeld = false)
    {
        if (extraInfo == SyntheticClickMarker)
        {
            return MouseGestureHookDecision.PassThrough;
        }

        if (button != _config.TriggerButton)
        {
            return _state == State.Idle
                ? MouseGestureHookDecision.PassThrough
                : OnCancelKeyOrButton($"other_button_{button.ToString().ToLowerInvariant()}");
        }

        _suppressNextTriggerUp = false;
        var orphanedCancel = _state == State.Active
            ? BuildEvent("cancelled", _lastX, _lastY, reason: "button_down_recovery")
            : null;
        if (!_config.Enabled || _config.Paused || hasModifierHeld)
        {
            ResetToIdle();
            return new MouseGestureHookDecision(Swallow: false, Event: orphanedCancel);
        }

        var target = resolveTarget();
        if (_config.Recording && desktopProcessId != 0 && target.ProcessId == desktopProcessId)
        {
            ResetToIdle();
            return new MouseGestureHookDecision(Swallow: false, Event: orphanedCancel);
        }

        if (!string.IsNullOrEmpty(target.ProcessName) && _config.ExcludedProcesses.Contains(target.ProcessName))
        {
            ResetToIdle();
            return new MouseGestureHookDecision(Swallow: false, Event: orphanedCancel);
        }

        if (_config.SuppressInFullscreen && target.IsFullscreen)
        {
            ResetToIdle();
            return new MouseGestureHookDecision(Swallow: false, Event: orphanedCancel);
        }

        _state = State.Pending;
        _activeButton = button;
        _sessionId = Guid.Empty;
        _startX = x;
        _startY = y;
        _anchorX = x;
        _anchorY = y;
        _lastX = x;
        _lastY = y;
        _lastTrailX = x;
        _lastTrailY = y;
        _pendingPoints.Clear();
        _pendingPoints.Add(new MouseGesturePointPayload(x, y));
        _pattern.Clear();
        _target = target;
        return new MouseGestureHookDecision(Swallow: true, Event: orphanedCancel);
    }

    public MouseGestureHookDecision OnMouseMove(int x, int y)
    {
        if (_state == State.Idle)
        {
            return MouseGestureHookDecision.PassThrough;
        }

        _lastX = x;
        _lastY = y;
        var dpi = _target.MonitorDpi == 0 ? 96u : _target.MonitorDpi;

        if (_state == State.Pending)
        {
            var lastPending = _pendingPoints[^1];
            var pdx = x - lastPending.X;
            var pdy = y - lastPending.Y;
            if (_pendingPoints.Count < MaxBufferedPendingPoints && pdx * pdx + pdy * pdy >= 16)
            {
                _pendingPoints.Add(new MouseGesturePointPayload(x, y));
            }

            var dx = x - _startX;
            var dy = y - _startY;
            var thresholdPx = ScaleDip(_config.ThresholdDip, dpi, 4);
            if ((long)dx * dx + (long)dy * dy < (long)thresholdPx * thresholdPx)
            {
                return MouseGestureHookDecision.PassThrough;
            }

            var initialDirection = ClassifyDirection(dx, dy);
            _state = State.Active;
            _sessionId = Guid.NewGuid();
            _pattern.Clear();
            if (initialDirection != '\0')
            {
                _pattern.Append(initialDirection);
            }
            _anchorX = x;
            _anchorY = y;
            _lastTrailX = x;
            _lastTrailY = y;

            IReadOnlyList<MouseGesturePointPayload>? startPoints = null;
            if (_config.TrackTrail)
            {
                if (_pendingPoints[^1].X != x || _pendingPoints[^1].Y != y)
                {
                    _pendingPoints.Add(new MouseGesturePointPayload(x, y));
                }
                startPoints = _pendingPoints.ToArray();
            }
            _pendingPoints.Clear();

            return new MouseGestureHookDecision(
                Swallow: false,
                Event: BuildEvent("started", x, y, points: startPoints));
        }

        // State.Active: track furthest point along current direction and detect turns.
        var segDx = x - _anchorX;
        var segDy = y - _anchorY;
        var lastDir = _pattern.Length > 0 ? _pattern[^1] : '\0';
        var segmentPx = ScaleDip(_config.SegmentDip, dpi, 8);
        var distSq = (long)segDx * segDx + (long)segDy * segDy;

        if (distSq >= (long)segmentPx * segmentPx)
        {
            var nextDir = ClassifyDirection(segDx, segDy);
            if (nextDir != '\0' && nextDir == lastDir)
            {
                _anchorX = x;
                _anchorY = y;
            }
            else if (nextDir != '\0' && _pattern.Length < MaxPatternLength)
            {
                _pattern.Append(nextDir);
                _anchorX = x;
                _anchorY = y;
                _lastTrailX = x;
                _lastTrailY = y;
                var pts = _config.TrackTrail
                    ? new[] { new MouseGesturePointPayload(x, y) }
                    : null;
                return new MouseGestureHookDecision(
                    Swallow: false,
                    Event: BuildEvent("updated", x, y, points: pts));
            }
        }
        else if (lastDir != '\0' && IsAdvancingAlong(lastDir, segDx, segDy))
        {
            _anchorX = x;
            _anchorY = y;
        }

        if (_config.TrackTrail)
        {
            var tdx = x - _lastTrailX;
            var tdy = y - _lastTrailY;
            if ((long)tdx * tdx + (long)tdy * tdy >= TrailEmitDistancePxSq)
            {
                _lastTrailX = x;
                _lastTrailY = y;
                return new MouseGestureHookDecision(
                    Swallow: false,
                    Event: BuildEvent("trail", x, y, points: new[] { new MouseGesturePointPayload(x, y) }));
            }
        }

        return MouseGestureHookDecision.PassThrough;
    }

    public MouseGestureHookDecision OnButtonUp(MouseGestureTriggerButton button, int x, int y, nuint extraInfo)
    {
        if (extraInfo == SyntheticClickMarker)
        {
            return MouseGestureHookDecision.PassThrough;
        }

        if (_suppressNextTriggerUp && button == _suppressedButton)
        {
            _suppressNextTriggerUp = false;
            ResetToIdle();
            return MouseGestureHookDecision.SwallowOnly;
        }

        if (_state == State.Idle || button != _activeButton)
        {
            return MouseGestureHookDecision.PassThrough;
        }

        if (_state == State.Pending)
        {
            var replayX = _startX;
            var replayY = _startY;
            var replayButton = _activeButton;
            ResetToIdle();
            return new MouseGestureHookDecision(
                Swallow: true,
                ReplayTriggerClick: true,
                ReplayButton: replayButton,
                ReplayX: replayX,
                ReplayY: replayY);
        }

        var committed = BuildEvent("committed", x, y);
        ResetToIdle();
        return new MouseGestureHookDecision(Swallow: true, Event: committed);
    }

    public MouseGestureHookDecision OnCancelKeyOrButton(string reason)
    {
        if (_state == State.Idle)
        {
            return MouseGestureHookDecision.PassThrough;
        }

        var cancelled = Cancel(reason, triggerButtonStillHeld: true);
        return new MouseGestureHookDecision(Swallow: true, Event: cancelled);
    }

    public MouseGestureEventPayload? Cancel(string reason, bool triggerButtonStillHeld)
    {
        if (_state == State.Idle)
        {
            return null;
        }

        var wasActive = _state == State.Active;
        var payload = wasActive ? BuildEvent("cancelled", _lastX, _lastY, reason: reason) : null;
        _suppressNextTriggerUp = triggerButtonStillHeld;
        _suppressedButton = _activeButton;
        ResetToIdle();
        return payload;
    }

    public static char ClassifyDirection(int dx, int dy)
    {
        var ax = Math.Abs(dx);
        var ay = Math.Abs(dy);
        if (ax == 0 && ay == 0) return '\0';
        if (ax >= ay)
        {
            if (ax * 100 < ay * 135) return '\0';
            return dx > 0 ? 'R' : 'L';
        }

        if (ay * 100 < ax * 135) return '\0';
        return dy > 0 ? 'D' : 'U';
    }

    private static bool IsAdvancingAlong(char direction, int dx, int dy) =>
        direction switch
        {
            'R' => dx > 0 && Math.Abs(dy) * 100 <= dx * 55,
            'L' => dx < 0 && Math.Abs(dy) * 100 <= (-dx) * 55,
            'D' => dy > 0 && Math.Abs(dx) * 100 <= dy * 55,
            'U' => dy < 0 && Math.Abs(dx) * 100 <= (-dy) * 55,
            _ => false
        };

    private static int ScaleDip(int dip, uint dpi, int minPx) =>
        Math.Max(minPx, (int)Math.Round(dip * (dpi / 96.0)));

    private void ResetToIdle()
    {
        _state = State.Idle;
        _sessionId = Guid.Empty;
        _pattern.Clear();
        _pendingPoints.Clear();
    }

    private MouseGestureEventPayload BuildEvent(
        string phase,
        int x,
        int y,
        IReadOnlyList<MouseGesturePointPayload>? points = null,
        string? reason = null) =>
        new(
            Phase: phase,
            SessionId: _sessionId,
            Pattern: _pattern.ToString(),
            TargetWindowHandle: _target.WindowHandle,
            TargetFocusWindowHandle: _target.FocusWindowHandle,
            TargetProcessId: _target.ProcessId,
            TargetProcessName: _target.ProcessName,
            CursorX: x,
            CursorY: y,
            CursorMonitorDpi: _target.MonitorDpi == 0 ? 96u : _target.MonitorDpi,
            CursorMonitor: _target.Monitor,
            Points: points,
            Reason: reason,
            NativeErrorCode: 0);
}
