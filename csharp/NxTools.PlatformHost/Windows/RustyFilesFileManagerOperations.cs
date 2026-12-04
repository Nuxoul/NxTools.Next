using System.Diagnostics;
using System.IO.Pipes;
using System.Runtime.InteropServices;
using System.Text;

namespace NxTools.PlatformHost.Windows;

internal enum RustyFilesWindowKind
{
    None,
    Browser,
    Picker
}

internal readonly record struct RustyFilesWindowInspection(
    RustyFilesWindowKind Kind,
    string? CurrentDirectory);

internal readonly record struct RustyFilesActiveState(
    string Directory,
    IReadOnlyList<string> SelectedPaths);

internal interface IRustyFilesWindowOperations
{
    bool IsMainWindow(long windowHandle);

    bool TryInspectWindow(
        long windowHandle,
        out RustyFilesWindowInspection inspection,
        out WindowsCommandResult? failure);

    WindowsCommandResult Navigate(
        long windowHandle,
        string targetDirectory);

    bool TryOpenFile(
        long windowHandle,
        string filePath,
        out string? error);

    bool TryActivate(long windowHandle, out string? error);
}

internal sealed record RustyFilesPaneState(long WindowHandle, uint ProcessId);

internal sealed class RustyFilesFileManagerOperations :
    IThirdPartyFileManagerOperations
{
    private readonly IRustyFilesWindowOperations _windows;

    public RustyFilesFileManagerOperations()
        : this(new PipeRustyFilesWindowOperations())
    {
    }

    internal RustyFilesFileManagerOperations(
        IRustyFilesWindowOperations windows)
    {
        _windows = windows;
    }

    public string Id => "RustyFiles";

    internal static bool IsRustyFilesProcessName(string? processName) =>
        string.Equals(
            Path.GetFileNameWithoutExtension(processName),
            "rustyfiles",
            StringComparison.OrdinalIgnoreCase);

    public bool TryCapture(
        ForegroundContext foreground,
        out ThirdPartyFileManagerCapture? capture,
        out WindowsCommandResult? failure)
    {
        capture = null;
        failure = null;
        if (!IsRustyFilesProcessName(foreground.ProcessName) ||
            !_windows.IsMainWindow(foreground.WindowHandle) ||
            !_windows.TryInspectWindow(
                foreground.WindowHandle,
                out var inspection,
                out failure) ||
            inspection.Kind != RustyFilesWindowKind.Browser)
        {
            return false;
        }
        var currentDirectory = ThirdPartyFileManagerPath.LooksLikeRootedDirectory(
            inspection.CurrentDirectory)
            ? inspection.CurrentDirectory
            : null;
        capture = new ThirdPartyFileManagerCapture(
            currentDirectory,
            new RustyFilesPaneState(
                foreground.WindowHandle,
                foreground.ProcessId));
        return true;
    }

    public bool CanNavigate(long windowHandle, object paneState) =>
        paneState is RustyFilesPaneState state &&
        state.WindowHandle == windowHandle &&
        _windows.IsMainWindow(windowHandle);

    public WindowsCommandResult Navigate(
        long windowHandle,
        string targetDirectory,
        object paneState)
    {
        if (paneState is not RustyFilesPaneState state ||
            state.WindowHandle != windowHandle)
        {
            return new WindowsCommandResult(
                false,
                "The captured RustyFiles window context is invalid.");
        }
        return _windows.Navigate(windowHandle, targetDirectory);
    }

    public bool TryActivate(
        long windowHandle,
        object paneState,
        out string? error)
    {
        if (paneState is not RustyFilesPaneState state ||
            state.WindowHandle != windowHandle)
        {
            error = "The captured RustyFiles window context is invalid.";
            return false;
        }
        return _windows.TryActivate(windowHandle, out error);
    }
}

internal static class RustyFilesNavProtocol
{
    internal static string PipeName(uint processId) =>
        $"rustyfiles-nav-{processId}";

    internal static string Escape(string value)
    {
        var builder = new StringBuilder(value.Length);
        foreach (var ch in value)
        {
            switch (ch)
            {
                case '\\':
                    builder.Append(@"\\");
                    break;
                case '\t':
                    builder.Append(@"\t");
                    break;
                case '\n':
                    builder.Append(@"\n");
                    break;
                case '\r':
                    builder.Append(@"\r");
                    break;
                default:
                    builder.Append(ch);
                    break;
            }
        }
        return builder.ToString();
    }

    internal static bool TryUnescape(string value, out string decoded)
    {
        var builder = new StringBuilder(value.Length);
        for (var i = 0; i < value.Length; i++)
        {
            var ch = value[i];
            if (ch != '\\')
            {
                builder.Append(ch);
                continue;
            }
            if (i + 1 >= value.Length)
            {
                decoded = string.Empty;
                return false;
            }
            i++;
            switch (value[i])
            {
                case '\\':
                    builder.Append('\\');
                    break;
                case 't':
                    builder.Append('\t');
                    break;
                case 'n':
                    builder.Append('\n');
                    break;
                case 'r':
                    builder.Append('\r');
                    break;
                default:
                    decoded = string.Empty;
                    return false;
            }
        }
        decoded = builder.ToString();
        return true;
    }

    internal static string EncodeInspect(long windowHandle) =>
        $"INSPECT\t{windowHandle}";

    internal static string EncodeGetActiveDir(long windowHandle) =>
        $"GET_ACTIVE_DIR\t{windowHandle}";

    internal static string EncodeGetActiveState(long windowHandle) =>
        $"GET_ACTIVE_STATE\t{windowHandle}";

    internal static string EncodeNavigate(
        long windowHandle,
        string targetDirectory) =>
        $"NAVIGATE\t{windowHandle}\t{Escape(targetDirectory)}";

    internal static string EncodeOpenFile(
        long windowHandle,
        string filePath) =>
        $"OPEN_FILE\t{windowHandle}\t{Escape(filePath)}";

    internal static bool TryParseInspectReply(
        string? line,
        out bool ok,
        out RustyFilesWindowKind kind,
        out string? payload)
    {
        ok = false;
        kind = RustyFilesWindowKind.None;
        payload = null;
        if (string.IsNullOrEmpty(line))
        {
            return false;
        }
        var trimmed = line.TrimEnd('\r', '\n');
        var firstTab = trimmed.IndexOf('\t');
        if (firstTab <= 0)
        {
            return false;
        }
        var prefix = trimmed[..firstTab];
        var rest = trimmed[(firstTab + 1)..];
        if (prefix.Equals("ERR", StringComparison.Ordinal))
        {
            if (rest.Contains('\t') ||
                !TryUnescape(rest, out var errCode) ||
                string.IsNullOrEmpty(errCode))
            {
                return false;
            }
            ok = false;
            payload = errCode;
            return true;
        }
        if (!prefix.Equals("OK", StringComparison.Ordinal))
        {
            return false;
        }
        var secondTab = rest.IndexOf('\t');
        if (secondTab <= 0)
        {
            return false;
        }
        var kindToken = rest[..secondTab];
        var rawPath = rest[(secondTab + 1)..];
        if (rawPath.Contains('\t') || !TryUnescape(rawPath, out var decodedPath))
        {
            return false;
        }
        kind = kindToken switch
        {
            "browser" => RustyFilesWindowKind.Browser,
            "picker" => RustyFilesWindowKind.Picker,
            _ => RustyFilesWindowKind.None
        };
        if (kind == RustyFilesWindowKind.None)
        {
            return false;
        }
        ok = true;
        payload = string.IsNullOrEmpty(decodedPath) ? null : decodedPath;
        return true;
    }

    internal static bool TryParseActiveStateReply(
        string? line,
        out bool ok,
        out RustyFilesActiveState state,
        out string? errorCode)
    {
        ok = false;
        state = default;
        errorCode = null;
        if (string.IsNullOrEmpty(line))
        {
            return false;
        }
        var trimmed = line.TrimEnd('\r', '\n');
        var firstTab = trimmed.IndexOf('\t');
        if (firstTab <= 0)
        {
            return false;
        }
        var prefix = trimmed[..firstTab];
        var rest = trimmed[(firstTab + 1)..];
        if (prefix.Equals("ERR", StringComparison.Ordinal))
        {
            if (rest.Contains('\t') ||
                !TryUnescape(rest, out var errCode) ||
                string.IsNullOrEmpty(errCode))
            {
                return false;
            }
            errorCode = errCode;
            return true;
        }
        if (!prefix.Equals("OK", StringComparison.Ordinal))
        {
            return false;
        }
        var secondTab = rest.IndexOf('\t');
        if (secondTab <= 0)
        {
            return false;
        }
        if (!rest[..secondTab].Equals("state", StringComparison.Ordinal))
        {
            return false;
        }
        var fields = rest[(secondTab + 1)..].Split('\t');
        if (fields.Length == 0 ||
            !TryUnescape(fields[0], out var directory) ||
            string.IsNullOrEmpty(directory))
        {
            return false;
        }
        var selected = new List<string>(Math.Max(0, fields.Length - 1));
        for (var i = 1; i < fields.Length; i++)
        {
            if (!TryUnescape(fields[i], out var item) || string.IsNullOrEmpty(item))
            {
                return false;
            }
            selected.Add(item);
        }
        ok = true;
        state = new RustyFilesActiveState(directory, selected);
        return true;
    }

    internal static bool TryParseReply(
        string? line,
        out bool ok,
        out string payload)
    {
        ok = false;
        payload = string.Empty;
        if (string.IsNullOrEmpty(line))
        {
            return false;
        }
        var trimmed = line.TrimEnd('\r', '\n');
        var separator = trimmed.IndexOf('\t');
        if (separator <= 0 || separator == trimmed.Length - 1)
        {
            return false;
        }
        var kind = trimmed[..separator];
        var rawPayload = trimmed[(separator + 1)..];
        if (rawPayload.Contains('\t') ||
            !TryUnescape(rawPayload, out var decoded) ||
            string.IsNullOrEmpty(decoded))
        {
            return false;
        }
        if (kind.Equals("OK", StringComparison.Ordinal))
        {
            ok = true;
            payload = decoded;
            return true;
        }
        if (kind.Equals("ERR", StringComparison.Ordinal))
        {
            ok = false;
            payload = decoded;
            return true;
        }
        return false;
    }
}

internal static class RustyFilesNavClient
{
    private const int ErrorFileNotFound = 2;
    private static readonly UTF8Encoding Utf8NoBom = new(false);

    internal static bool TrySendRaw(
        string pipeName,
        string requestLine,
        int connectTimeoutMs,
        int totalTimeoutMs,
        out string? replyLine,
        out string? transportError,
        out int? nativeErrorCode)
    {
        replyLine = null;
        transportError = null;
        nativeErrorCode = null;
        if (string.IsNullOrWhiteSpace(pipeName) ||
            string.IsNullOrWhiteSpace(requestLine))
        {
            transportError = "Invalid RustyFiles control pipe request.";
            return false;
        }
        var fullPipePath = $@"\\.\pipe\{pipeName}";
        if (!WaitNamedPipe(fullPipePath, (uint)Math.Max(1, connectTimeoutMs)))
        {
            var win32Error = Marshal.GetLastWin32Error();
            nativeErrorCode = win32Error;
            transportError = win32Error == ErrorFileNotFound
                ? "RustyFiles navigation control pipe is unavailable."
                : $"RustyFiles navigation control pipe did not become ready (Win32 error {win32Error}).";
            return false;
        }

        using var cts = new CancellationTokenSource(Math.Max(100, totalTimeoutMs));
        try
        {
            using var pipe = new NamedPipeClientStream(
                ".",
                pipeName,
                PipeDirection.InOut,
                PipeOptions.Asynchronous);
            pipe.ConnectAsync(Math.Max(1, connectTimeoutMs), cts.Token)
                .GetAwaiter()
                .GetResult();
            using var writer = new StreamWriter(
                pipe,
                Utf8NoBom,
                bufferSize: 1024,
                leaveOpen: true)
            {
                NewLine = "\n",
                AutoFlush = true
            };
            using var reader = new StreamReader(
                pipe,
                Utf8NoBom,
                detectEncodingFromByteOrderMarks: false,
                bufferSize: 1024,
                leaveOpen: true);

            writer.WriteLineAsync(requestLine.AsMemory(), cts.Token)
                .GetAwaiter()
                .GetResult();
            replyLine = reader.ReadLineAsync(cts.Token)
                .AsTask()
                .GetAwaiter()
                .GetResult();
            if (string.IsNullOrEmpty(replyLine))
            {
                transportError = "RustyFiles closed the control pipe without replying.";
                return false;
            }
            return true;
        }
        catch (OperationCanceledException)
        {
            transportError = "RustyFiles did not respond before timeout.";
            return false;
        }
        catch (TimeoutException)
        {
            transportError = "RustyFiles did not respond before timeout.";
            return false;
        }
        catch (IOException error)
        {
            nativeErrorCode = error.HResult & 0xFFFF;
            transportError = "Communication with RustyFiles was interrupted.";
            return false;
        }
        catch (UnauthorizedAccessException error)
        {
            nativeErrorCode = error.HResult & 0xFFFF;
            transportError = "Access to the RustyFiles control pipe was denied.";
            return false;
        }
    }

    internal static bool TrySend(
        string pipeName,
        string requestLine,
        int connectTimeoutMs,
        int totalTimeoutMs,
        out bool ok,
        out string payload,
        out string? transportError,
        out int? nativeErrorCode)
    {
        ok = false;
        payload = string.Empty;
        if (!TrySendRaw(
                pipeName,
                requestLine,
                connectTimeoutMs,
                totalTimeoutMs,
                out var replyLine,
                out transportError,
                out nativeErrorCode))
        {
            return false;
        }
        if (!RustyFilesNavProtocol.TryParseReply(replyLine, out ok, out payload))
        {
            transportError = "RustyFiles returned an unrecognized control reply.";
            return false;
        }
        return true;
    }

    internal static bool TryInspect(
        string pipeName,
        long windowHandle,
        int connectTimeoutMs,
        int totalTimeoutMs,
        out RustyFilesWindowInspection inspection,
        out string? transportError,
        out int? nativeErrorCode)
    {
        inspection = default;
        if (!TrySendRaw(
                pipeName,
                RustyFilesNavProtocol.EncodeInspect(windowHandle),
                connectTimeoutMs,
                totalTimeoutMs,
                out var replyLine,
                out transportError,
                out nativeErrorCode))
        {
            return false;
        }
        if (RustyFilesNavProtocol.TryParseInspectReply(
                replyLine,
                out var ok,
                out var kind,
                out var payload))
        {
            if (ok)
            {
                inspection = new RustyFilesWindowInspection(kind, payload);
                return true;
            }
            // Compatibility fallback for older RustyFiles nav_pipe builds without INSPECT.
            if (string.Equals(payload, "invalid_request", StringComparison.Ordinal) &&
                TrySend(
                    pipeName,
                    RustyFilesNavProtocol.EncodeGetActiveDir(windowHandle),
                    connectTimeoutMs,
                    totalTimeoutMs,
                    out var legacyOk,
                    out var legacyDir,
                    out transportError,
                    out nativeErrorCode) &&
                legacyOk)
            {
                inspection = new RustyFilesWindowInspection(
                    RustyFilesWindowKind.Browser,
                    legacyDir);
                return true;
            }
            return false;
        }
        transportError = "RustyFiles returned an unrecognized inspection reply.";
        return false;
    }

    internal static bool TryGetActiveState(
        string pipeName,
        long windowHandle,
        int connectTimeoutMs,
        int totalTimeoutMs,
        out RustyFilesActiveState state,
        out string? errorCode,
        out string? transportError,
        out int? nativeErrorCode)
    {
        state = default;
        errorCode = null;
        if (!TrySendRaw(
                pipeName,
                RustyFilesNavProtocol.EncodeGetActiveState(windowHandle),
                connectTimeoutMs,
                totalTimeoutMs,
                out var replyLine,
                out transportError,
                out nativeErrorCode))
        {
            return false;
        }
        if (RustyFilesNavProtocol.TryParseActiveStateReply(
                replyLine,
                out var ok,
                out state,
                out errorCode))
        {
            return ok;
        }
        transportError = "RustyFiles returned an unrecognized active-state reply.";
        return false;
    }

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool WaitNamedPipe(string pipeName, uint timeoutMs);
}

internal sealed class PipeRustyFilesWindowOperations :
    IRustyFilesWindowOperations
{
    private const int GwlExStyle = -20;
    private const long WsExToolWindow = 0x00000080L;
    private const uint GaRoot = 2;
    private const int CaptureConnectTimeoutMs = 250;
    private const int CaptureTotalTimeoutMs = 500;
    private const int NavigateConnectTimeoutMs = 300;
    private const int NavigateTotalTimeoutMs = 1_500;

    internal static readonly PipeRustyFilesWindowOperations Shared = new();

    public bool IsMainWindow(long windowHandle) =>
        TryGetMainWindowProcessId(windowHandle, out _);

    public bool TryInspectWindow(
        long windowHandle,
        out RustyFilesWindowInspection inspection,
        out WindowsCommandResult? failure)
    {
        inspection = default;
        failure = null;
        if (!TryGetMainWindowProcessId(windowHandle, out var pid))
        {
            return false;
        }
        return RustyFilesNavClient.TryInspect(
            RustyFilesNavProtocol.PipeName(pid),
            windowHandle,
            CaptureConnectTimeoutMs,
            CaptureTotalTimeoutMs,
            out inspection,
            out _,
            out _);
    }

    internal bool TryInspectPickerWindow(
        long windowHandle,
        out string? currentDirectory)
    {
        currentDirectory = null;
        if (!TryInspectWindow(windowHandle, out var inspection, out _) ||
            inspection.Kind != RustyFilesWindowKind.Picker)
        {
            return false;
        }
        currentDirectory = ThirdPartyFileManagerPath.LooksLikeRootedDirectory(
            inspection.CurrentDirectory)
            ? inspection.CurrentDirectory
            : null;
        return true;
    }

    public WindowsCommandResult Navigate(
        long windowHandle,
        string targetDirectory)
    {
        if (!TryGetMainWindowProcessId(windowHandle, out var pid))
        {
            return new WindowsCommandResult(
                false,
                "The captured RustyFiles window is no longer available.");
        }
        if (!RustyFilesNavClient.TrySend(
                RustyFilesNavProtocol.PipeName(pid),
                RustyFilesNavProtocol.EncodeNavigate(
                    windowHandle,
                    targetDirectory),
                NavigateConnectTimeoutMs,
                NavigateTotalTimeoutMs,
                out var ok,
                out var payload,
                out var transportError,
                out var nativeErrorCode))
        {
            return new WindowsCommandResult(
                false,
                transportError ??
                "RustyFiles did not respond to the directory navigation request.",
                Fatal: true,
                NativeErrorCode: nativeErrorCode);
        }
        if (!ok)
        {
            return payload switch
            {
                "no_window" => new WindowsCommandResult(
                    false,
                    "The captured RustyFiles window is no longer available."),
                "invalid_path" => new WindowsCommandResult(
                    false,
                    "The directory selected in Quick Launch no longer exists."),
                "timeout" => new WindowsCommandResult(
                    false,
                    "RustyFiles did not finish directory navigation before timeout.",
                    Fatal: true),
                _ => new WindowsCommandResult(
                    false,
                    "RustyFiles could not switch the captured window to the requested directory.")
            };
        }
        if (!ThirdPartyFileManagerPath.SameDirectory(payload, targetDirectory))
        {
            return new WindowsCommandResult(
                false,
                "RustyFiles did not confirm the requested directory.");
        }
        return new WindowsCommandResult(true);
    }

    public bool TryOpenFile(
        long windowHandle,
        string filePath,
        out string? error)
    {
        error = null;
        if (!TryGetMainWindowProcessId(windowHandle, out var pid))
        {
            error = "The captured RustyFiles file dialog is no longer available.";
            return false;
        }
        string normalized;
        try
        {
            normalized = Path.GetFullPath(filePath);
        }
        catch (Exception exception)
            when (exception is ArgumentException or NotSupportedException)
        {
            error = "The selected file path is invalid.";
            return false;
        }
        if (!RustyFilesNavClient.TrySend(
                RustyFilesNavProtocol.PipeName(pid),
                RustyFilesNavProtocol.EncodeOpenFile(windowHandle, normalized),
                NavigateConnectTimeoutMs,
                NavigateTotalTimeoutMs,
                out var ok,
                out var payload,
                out var transportError,
                out _))
        {
            error = transportError ?? "RustyFiles did not respond to the open-file request.";
            return false;
        }
        if (!ok)
        {
            error = payload switch
            {
                "no_window" or "not_picker" =>
                    "The captured RustyFiles file dialog is no longer available.",
                "invalid_path" =>
                    "The selected file no longer exists.",
                _ =>
                    "RustyFiles could not open the selected file in the captured dialog."
            };
            return false;
        }
        return true;
    }

    public bool TryActivate(long windowHandle, out string? error)
    {
        if (WindowsPlatformAdapter.TryActivateNativeWindow(windowHandle))
        {
            error = null;
            return true;
        }
        error = "Windows did not restore the captured RustyFiles window.";
        return false;
    }

    private static bool TryGetMainWindowProcessId(
        long windowHandle,
        out uint processId)
    {
        processId = 0;
        var hwnd = new IntPtr(windowHandle);
        if (hwnd == IntPtr.Zero ||
            !IsWindow(hwnd) ||
            !IsWindowVisible(hwnd) ||
            GetAncestor(hwnd, GaRoot) != hwnd)
        {
            return false;
        }
        var exStyle = GetWindowLongPtrW(hwnd, GwlExStyle).ToInt64();
        if ((exStyle & WsExToolWindow) != 0)
        {
            return false;
        }
        _ = GetWindowThreadProcessId(hwnd, out var pid);
        if (pid == 0)
        {
            return false;
        }
        try
        {
            using var process = Process.GetProcessById((int)pid);
            if (!RustyFilesFileManagerOperations.IsRustyFilesProcessName(
                    process.ProcessName))
            {
                return false;
            }
            processId = pid;
            return true;
        }
        catch (ArgumentException)
        {
            return false;
        }
        catch (InvalidOperationException)
        {
            return false;
        }
    }

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool IsWindow(IntPtr window);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool IsWindowVisible(IntPtr window);

    [DllImport("user32.dll")]
    private static extern IntPtr GetAncestor(IntPtr window, uint flags);

    [DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW", SetLastError = true)]
    private static extern IntPtr GetWindowLongPtrW(IntPtr window, int index);

    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(
        IntPtr window,
        out uint processId);
}
