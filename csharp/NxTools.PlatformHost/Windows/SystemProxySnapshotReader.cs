using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text.Json;
using System.Text.Json.Serialization;
using Microsoft.Win32.SafeHandles;
using NxTools.PlatformHost.Diagnostics;
using NxTools.PlatformHost.Protocol;

namespace NxTools.PlatformHost.Windows;

internal sealed record SystemProxyEndpoint(string Protocol, string Host, ushort Port);
internal sealed record SystemProxySnapshot(
    bool AutoDetect,
    bool PacConfigured,
    SystemProxyEndpoint[] Endpoints,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    string? AutoConfigUrl = null);

internal sealed record ResolvedSystemProxy(
    string Decision,
    string[] Endpoints,
    bool FallbackDirect,
    string Source);

internal sealed record SystemIeProxyConfig(
    bool AutoDetect,
    string? AutoConfigUrl,
    string? Proxy,
    string? ProxyBypass);

internal sealed record WinHttpPacOutcome(
    bool Success,
    uint AccessType,
    string? Proxy,
    string? ProxyBypass,
    int NativeErrorCode);

internal static class SystemProxySnapshotReader
{
    private const uint WinHttpAccessTypeNoProxy = 1;
    private const uint WinHttpAccessTypeNamedProxy = 3;
    private const uint WinHttpAutoProxyAutoDetect = 0x00000001;
    private const uint WinHttpAutoProxyConfigUrl = 0x00000002;
    private const uint WinHttpAutoDetectTypeDhcp = 0x00000001;
    private const uint WinHttpAutoDetectTypeDnsA = 0x00000002;
    private const int ErrorTimeout = 1460;
    private const int ErrorWinHttpTimeout = 12002;
    private const int ErrorWinHttpLoginFailure = 12015;
    private const int ErrorWinHttpAutoProxyServiceError = 12178;
    private const int MaxTargetUrlLength = 4096;
    private const int MaxAutoConfigUrlLength = 2048;
    private const int MaxConcurrentResolutions = 4;
    // WinHTTP keeps one detected URL and script per session until the local address changes. The
    // bound picks up a script edited in place, like the desktop's own per-host result cache.
    private const int AutoProxySessionLifetimeMilliseconds = 60_000;
    // The desktop stops waiting for one resolution after this long and uses its static route.
    private static readonly TimeSpan ResolutionQueueTimeout = TimeSpan.FromSeconds(4);
    private static readonly SemaphoreSlim ResolutionSlots =
        new(MaxConcurrentResolutions, MaxConcurrentResolutions);
    private static readonly object AutoProxySessionGate = new();
    private static WinHttpSession? _autoProxySession;
    private static long _autoProxySessionOpenedAt;
    private static SystemIeProxyConfig? _autoProxySessionConfig;

    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.SnakeCaseLower,
        DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull
    };

    internal static WindowsCommandResult Read(Guid correlation, IPlatformLog log)
    {
        var started = System.Diagnostics.Stopwatch.GetTimestamp();
        SafeLog(log, "info", "system.proxy.snapshot.start", correlation, new Dictionary<string, object?> { ["stage"] = "native_read" });
        NativeConfiguration config = default;
        WindowsCommandResult result;
        try
        {
            if (!WinHttpGetIEProxyConfigForCurrentUser(out config))
                throw new Win32Exception(Marshal.GetLastWin32Error());
            var autoConfigUrl = NormalizeAutoConfigUrl(Marshal.PtrToStringUni(config.AutoConfigUrl));
            var snapshot = Parse(
                Marshal.PtrToStringUni(config.Proxy),
                config.AutoDetect,
                autoConfigUrl is not null || config.AutoConfigUrl != IntPtr.Zero,
                autoConfigUrl);
            result = new(true, Data: JsonSerializer.Serialize(snapshot, JsonOptions));
        }
        catch (Exception failure) when (failure is Win32Exception or InvalidDataException)
        {
            result = new(false, "system_proxy_read_failed", NativeErrorCode: failure is Win32Exception native ? native.NativeErrorCode : 13);
        }
        finally
        {
            if (config.Proxy != IntPtr.Zero) _ = GlobalFree(config.Proxy);
            if (config.ProxyBypass != IntPtr.Zero) _ = GlobalFree(config.ProxyBypass);
            if (config.AutoConfigUrl != IntPtr.Zero) _ = GlobalFree(config.AutoConfigUrl);
        }
        SafeLog(log, result.Success ? "info" : "warning", "system.proxy.snapshot.terminal", correlation,
            new Dictionary<string, object?> { ["success"] = result.Success, ["native_error_code"] = result.NativeErrorCode,
                ["elapsed_ms"] = System.Diagnostics.Stopwatch.GetElapsedTime(started).TotalMilliseconds });
        return result;
    }

    // Detection and script download block inside WinHTTP; callers over the limit wait here
    // without holding a thread.
    internal static async Task<WindowsCommandResult> ResolveForUrlAsync(
        ResolveSystemProxyForUrlCommand command,
        Guid correlation,
        IPlatformLog log,
        CancellationToken cancellationToken)
    {
        if (!await ResolutionSlots.WaitAsync(ResolutionQueueTimeout, cancellationToken))
        {
            SafeLog(log, "warning", "system_proxy.resolve_pac", correlation,
                new Dictionary<string, object?>
                {
                    ["source"] = "busy",
                    ["decision"] = "direct",
                    ["endpoint_count"] = 0,
                    ["native_error_code"] = ErrorTimeout,
                    ["elapsed_ms"] = ResolutionQueueTimeout.TotalMilliseconds
                });
            return new(false, "system_proxy_resolve_busy", NativeErrorCode: ErrorTimeout);
        }
        try
        {
            return ResolveForUrlWithBackend(
                command,
                correlation,
                log,
                ReadAutoProxyConfig,
                EvaluateAutoProxyNative);
        }
        finally
        {
            ResolutionSlots.Release();
        }
    }

    internal static WindowsCommandResult ResolveForUrlWithBackend(
        ResolveSystemProxyForUrlCommand command,
        Guid correlation,
        IPlatformLog log,
        Func<SystemIeProxyConfig> readIeConfig,
        Func<string, bool, string?, WinHttpPacOutcome> evaluateAutoProxy)
    {
        var started = System.Diagnostics.Stopwatch.GetTimestamp();
        if (!TryValidateTargetUrl(command.TargetUrl, out var targetUri))
        {
            SafeLog(log, "warning", "system_proxy.resolve_pac", correlation,
                new Dictionary<string, object?>
                {
                    ["source"] = "invalid",
                    ["decision"] = "direct",
                    ["endpoint_count"] = 0,
                    ["native_error_code"] = 87,
                    ["elapsed_ms"] = System.Diagnostics.Stopwatch.GetElapsedTime(started).TotalMilliseconds
                });
            return new(false, "invalid_target_url", NativeErrorCode: 87);
        }

        SystemIeProxyConfig ieConfig;
        try
        {
            ieConfig = readIeConfig();
        }
        catch (Win32Exception failure)
        {
            SafeLog(log, "warning", "system_proxy.resolve_pac", correlation,
                new Dictionary<string, object?>
                {
                    ["source"] = "direct",
                    ["decision"] = "direct",
                    ["endpoint_count"] = 0,
                    ["native_error_code"] = failure.NativeErrorCode,
                    ["elapsed_ms"] = System.Diagnostics.Stopwatch.GetElapsedTime(started).TotalMilliseconds
                });
            return new(false, "system_proxy_read_failed", NativeErrorCode: failure.NativeErrorCode);
        }

        ResolvedSystemProxy? resolved = null;
        int? lastNativeError = null;

        var autoConfigUrl = NormalizeAutoConfigUrl(ieConfig.AutoConfigUrl);
        if (autoConfigUrl is not null)
        {
            var pacOutcome = evaluateAutoProxy(targetUri.AbsoluteUri, false, autoConfigUrl);
            if (pacOutcome.Success)
            {
                resolved = BuildAutoProxyDecision(pacOutcome, targetUri.Scheme, "pac_url");
            }
            else
            {
                lastNativeError = pacOutcome.NativeErrorCode;
            }
        }

        if (resolved is null && ieConfig.AutoDetect)
        {
            var wpadOutcome = evaluateAutoProxy(targetUri.AbsoluteUri, true, null);
            if (wpadOutcome.Success)
            {
                resolved = BuildAutoProxyDecision(wpadOutcome, targetUri.Scheme, "wpad");
            }
            else
            {
                lastNativeError = wpadOutcome.NativeErrorCode;
            }
        }

        if (resolved is null)
        {
            var staticEndpoints = ResolveStaticProxyForTarget(ieConfig.Proxy, ieConfig.ProxyBypass, targetUri);
            resolved = staticEndpoints.Length > 0
                ? new ResolvedSystemProxy("proxy", staticEndpoints, lastNativeError.HasValue, "static")
                : new ResolvedSystemProxy("direct", Array.Empty<string>(), lastNativeError.HasValue, "direct");
        }

        SafeLog(log, lastNativeError.HasValue ? "warning" : "info", "system_proxy.resolve_pac", correlation,
            new Dictionary<string, object?>
            {
                ["source"] = resolved.Source,
                ["decision"] = resolved.Decision,
                ["endpoint_count"] = resolved.Endpoints.Length,
                ["native_error_code"] = lastNativeError,
                ["elapsed_ms"] = System.Diagnostics.Stopwatch.GetElapsedTime(started).TotalMilliseconds
            });

        return new(true, Data: JsonSerializer.Serialize(resolved, JsonOptions));
    }

    private static ResolvedSystemProxy BuildAutoProxyDecision(
        WinHttpPacOutcome outcome,
        string targetScheme,
        string source)
    {
        if (outcome.AccessType == WinHttpAccessTypeNoProxy || string.IsNullOrWhiteSpace(outcome.Proxy))
        {
            return new ResolvedSystemProxy("direct", Array.Empty<string>(), false, source);
        }
        var endpoints = ParsePacProxyList(outcome.Proxy, targetScheme, out var fallbackDirect);
        return endpoints.Length > 0
            ? new ResolvedSystemProxy("proxy", endpoints, fallbackDirect, source)
            : new ResolvedSystemProxy("direct", Array.Empty<string>(), fallbackDirect, source);
    }

    private static SystemIeProxyConfig ReadCurrentUserIeConfigNative()
    {
        NativeConfiguration config = default;
        try
        {
            if (!WinHttpGetIEProxyConfigForCurrentUser(out config))
                throw new Win32Exception(Marshal.GetLastWin32Error());
            return new SystemIeProxyConfig(
                config.AutoDetect,
                Marshal.PtrToStringUni(config.AutoConfigUrl),
                Marshal.PtrToStringUni(config.Proxy),
                Marshal.PtrToStringUni(config.ProxyBypass));
        }
        finally
        {
            if (config.Proxy != IntPtr.Zero) _ = GlobalFree(config.Proxy);
            if (config.ProxyBypass != IntPtr.Zero) _ = GlobalFree(config.ProxyBypass);
            if (config.AutoConfigUrl != IntPtr.Zero) _ = GlobalFree(config.AutoConfigUrl);
        }
    }

    private static SystemIeProxyConfig ReadAutoProxyConfig()
    {
        var config = ReadCurrentUserIeConfigNative();
        lock (AutoProxySessionGate)
        {
            if (config != _autoProxySessionConfig)
            {
                RetireAutoProxySessionLocked();
                _autoProxySessionConfig = config;
            }
        }
        return config;
    }

    // The caller owns one reference and must DangerousRelease it, so retiring the shared session
    // never closes the native handle under a call in progress.
    private static WinHttpSession? LeaseAutoProxySession(out int nativeErrorCode)
    {
        lock (AutoProxySessionGate)
        {
            nativeErrorCode = 0;
            var age = Environment.TickCount64 - _autoProxySessionOpenedAt;
            if (_autoProxySession is null || age >= AutoProxySessionLifetimeMilliseconds)
            {
                RetireAutoProxySessionLocked();
                var opened = WinHttpOpen(
                    "NxTools.PlatformHost/1.0", WinHttpAccessTypeNoProxy, null, null, 0);
                if (opened.IsInvalid)
                {
                    nativeErrorCode = Marshal.GetLastWin32Error();
                    opened.Dispose();
                    return null;
                }
                _autoProxySession = opened;
                _autoProxySessionOpenedAt = Environment.TickCount64;
            }
            var referenced = false;
            _autoProxySession.DangerousAddRef(ref referenced);
            return _autoProxySession;
        }
    }

    private static void RetireAutoProxySessionLocked()
    {
        _autoProxySession?.Dispose();
        _autoProxySession = null;
    }

    private static WinHttpPacOutcome EvaluateAutoProxyNative(
        string targetUrl,
        bool useAutoDetect,
        string? autoConfigUrl)
    {
        var session = LeaseAutoProxySession(out var nativeErrorCode);
        if (session is null)
        {
            return new WinHttpPacOutcome(
                false, WinHttpAccessTypeNoProxy, null, null, nativeErrorCode);
        }
        WinHttpProxyInfo proxyInfo = default;
        try
        {
            var autoOptions = new WinHttpAutoProxyOptions
            {
                Flags = useAutoDetect ? WinHttpAutoProxyAutoDetect : WinHttpAutoProxyConfigUrl,
                AutoDetectFlags = useAutoDetect ? (WinHttpAutoDetectTypeDhcp | WinHttpAutoDetectTypeDnsA) : 0,
                AutoConfigUrl = useAutoDetect ? null : autoConfigUrl,
                ReservedPointer = IntPtr.Zero,
                ReservedDword = 0,
                AutoLogonIfChallenged = false
            };

            // WinHTTP caches the detected URL and script only without automatic logon, so
            // credentials are offered only when the script host asks for them.
            var succeeded = WinHttpGetProxyForUrl(
                session, targetUrl, ref autoOptions, out proxyInfo);
            nativeErrorCode = succeeded ? 0 : Marshal.GetLastWin32Error();
            if (nativeErrorCode == ErrorWinHttpLoginFailure)
            {
                autoOptions.AutoLogonIfChallenged = true;
                succeeded = WinHttpGetProxyForUrl(
                    session, targetUrl, ref autoOptions, out proxyInfo);
                nativeErrorCode = succeeded ? 0 : Marshal.GetLastWin32Error();
            }
            if (!succeeded)
            {
                if (nativeErrorCode is ErrorWinHttpTimeout or ErrorWinHttpAutoProxyServiceError)
                {
                    // A session whose resolver call timed out keeps failing later calls.
                    lock (AutoProxySessionGate)
                    {
                        if (ReferenceEquals(_autoProxySession, session))
                        {
                            RetireAutoProxySessionLocked();
                        }
                    }
                }
                return new WinHttpPacOutcome(
                    false, WinHttpAccessTypeNoProxy, null, null, nativeErrorCode);
            }

            var proxy = Marshal.PtrToStringUni(proxyInfo.Proxy);
            var bypass = Marshal.PtrToStringUni(proxyInfo.ProxyBypass);
            return new WinHttpPacOutcome(true, proxyInfo.AccessType, proxy, bypass, 0);
        }
        finally
        {
            if (proxyInfo.Proxy != IntPtr.Zero) _ = GlobalFree(proxyInfo.Proxy);
            if (proxyInfo.ProxyBypass != IntPtr.Zero) _ = GlobalFree(proxyInfo.ProxyBypass);
            session.DangerousRelease();
        }
    }

    internal static bool TryValidateTargetUrl(string? targetUrl, out Uri uri)
    {
        uri = null!;
        if (string.IsNullOrWhiteSpace(targetUrl) || targetUrl.Length > MaxTargetUrlLength)
            return false;
        if (targetUrl.Any(char.IsControl))
            return false;
        if (!Uri.TryCreate(targetUrl, UriKind.Absolute, out var parsed))
            return false;
        if (parsed.Scheme is not ("http" or "https" or "ftp" or "ws" or "wss"))
            return false;
        if (string.IsNullOrEmpty(parsed.Host))
            return false;
        uri = parsed;
        return true;
    }

    internal static string[] ParsePacProxyList(
        string? proxyList,
        string targetScheme,
        out bool fallbackDirect)
    {
        fallbackDirect = false;
        if (string.IsNullOrWhiteSpace(proxyList) || proxyList.Length > 8192)
            return Array.Empty<string>();

        var normalizedScheme = targetScheme.ToLowerInvariant();
        var primary = new List<string>();
        var fallback = new List<string>();
        var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);

        foreach (var rawEntry in proxyList.Split(';', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries))
        {
            if (rawEntry.Equals("DIRECT", StringComparison.OrdinalIgnoreCase))
            {
                fallbackDirect = true;
                continue;
            }

            if (rawEntry.Contains('='))
            {
                var pair = rawEntry.Split('=', 2, StringSplitOptions.TrimEntries);
                var proto = pair[0].ToLowerInvariant();
                var addr = pair[1];
                if (string.IsNullOrEmpty(addr)) continue;
                switch (proto)
                {
                    case "http":
                        if (normalizedScheme is "http" or "ws")
                        {
                            if (TryFormatProxyUri(addr, "http", out var uri) && seen.Add(uri))
                                primary.Add(uri);
                        }
                        break;
                    case "https":
                        if (normalizedScheme is "https" or "wss")
                        {
                            if (TryFormatProxyUri(addr, "http", out var uri) && seen.Add(uri))
                                primary.Add(uri);
                        }
                        break;
                    case "socks":
                    case "socks5":
                    case "socks5h":
                        if (TryFormatProxyUri(addr, "socks5h", out var socksUri) && seen.Add(socksUri))
                            fallback.Add(socksUri);
                        break;
                    case "socks4":
                    case "socks4a":
                        if (TryFormatProxyUri(addr, proto, out var socks4Uri) && seen.Add(socks4Uri))
                            fallback.Add(socks4Uri);
                        break;
                }
                continue;
            }

            if (TrySplitPacKeyword(rawEntry, out var keyword, out var target))
            {
                var defaultScheme = keyword switch
                {
                    "PROXY" or "HTTP" => "http",
                    "HTTPS" => "https",
                    "SOCKS" or "SOCKS5" or "SOCKS5H" => "socks5h",
                    "SOCKS4" => "socks4",
                    "SOCKS4A" => "socks4a",
                    _ => null
                };
                if (defaultScheme is not null && TryFormatProxyUri(target, defaultScheme, out var uri) && seen.Add(uri))
                    primary.Add(uri);
                continue;
            }

            if (TryFormatProxyUri(rawEntry, "http", out var bareUri) && seen.Add(bareUri))
                primary.Add(bareUri);
        }

        primary.AddRange(fallback);
        if (primary.Count > 8)
            return primary.Take(8).ToArray();
        return primary.ToArray();
    }

    internal static string[] ResolveStaticProxyForTarget(
        string? proxy,
        string? proxyBypass,
        Uri targetUri)
    {
        if (string.IsNullOrWhiteSpace(proxy))
            return Array.Empty<string>();
        var port = targetUri.IsDefaultPort
            ? GetDefaultPort(targetUri.Scheme)
            : (ushort?)targetUri.Port;
        if (IsHostBypassed(targetUri.Host, port, proxyBypass))
            return Array.Empty<string>();
        return ParsePacProxyList(proxy, targetUri.Scheme, out _);
    }

    private static ushort? GetDefaultPort(string scheme) => scheme switch
    {
        "http" or "ws" => 80,
        "https" or "wss" => 443,
        "ftp" => 21,
        _ => null
    };

    internal static bool IsHostBypassed(string host, ushort? port, string? bypassList)
    {
        if (string.IsNullOrWhiteSpace(bypassList))
            return false;
        var hostLower = host.Trim('[', ']').ToLowerInvariant();
        var hostWithPort = port.HasValue ? $"{hostLower}:{port.Value}" : null;

        foreach (var raw in bypassList.Split([';', ','], StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries))
        {
            if (raw.Equals("<local>", StringComparison.OrdinalIgnoreCase))
            {
                if (!hostLower.Contains('.') || hostLower is "localhost" or "127.0.0.1" or "::1")
                    return true;
                continue;
            }

            var pat = raw.ToLowerInvariant();
            if (pat.StartsWith("http://", StringComparison.Ordinal)) pat = pat["http://".Length..];
            else if (pat.StartsWith("https://", StringComparison.Ordinal)) pat = pat["https://".Length..];
            if (pat.Length == 0) continue;

            if (pat.StartsWith("*.", StringComparison.Ordinal))
            {
                var suffix = pat[2..];
                if (hostLower == suffix || hostLower.EndsWith("." + suffix, StringComparison.Ordinal))
                    return true;
                continue;
            }

            if (pat.StartsWith(".", StringComparison.Ordinal))
            {
                var suffix = pat[1..];
                if (hostLower == suffix || hostLower.EndsWith("." + suffix, StringComparison.Ordinal))
                    return true;
                continue;
            }

            if (pat.Contains('*'))
            {
                if (WildcardMatch(pat, hostLower) || (hostWithPort is not null && WildcardMatch(pat, hostWithPort)))
                    return true;
                continue;
            }

            if (hostLower == pat || hostWithPort == pat)
                return true;
        }
        return false;
    }

    private static bool WildcardMatch(string pattern, string text)
    {
        int pi = 0, ti = 0, starPi = -1, starTi = 0;
        while (ti < text.Length)
        {
            if (pi < pattern.Length && pattern[pi] == text[ti])
            {
                pi++;
                ti++;
            }
            else if (pi < pattern.Length && pattern[pi] == '*')
            {
                starPi = pi++;
                starTi = ti;
            }
            else if (starPi >= 0)
            {
                pi = starPi + 1;
                ti = ++starTi;
            }
            else
            {
                return false;
            }
        }
        while (pi < pattern.Length && pattern[pi] == '*') pi++;
        return pi == pattern.Length;
    }

    private static bool TrySplitPacKeyword(string entry, out string keyword, out string target)
    {
        keyword = string.Empty;
        target = string.Empty;
        var sep = entry.IndexOfAny([' ', '\t']);
        if (sep <= 0) return false;
        keyword = entry[..sep].Trim().ToUpperInvariant();
        target = entry[(sep + 1)..].Trim();
        return target.Length > 0 && keyword is "PROXY" or "HTTP" or "HTTPS" or "SOCKS" or "SOCKS5" or "SOCKS5H" or "SOCKS4" or "SOCKS4A";
    }

    private static bool TryFormatProxyUri(string rawAddress, string defaultScheme, out string formatted)
    {
        formatted = string.Empty;
        if (string.IsNullOrWhiteSpace(rawAddress) || rawAddress.Length > 512)
            return false;
        if (rawAddress.Any(c => char.IsWhiteSpace(c) || char.IsControl(c) || c == '@'))
            return false;

        var candidate = rawAddress.Contains("://", StringComparison.Ordinal)
            ? rawAddress
            : $"{defaultScheme}://{rawAddress}";
        if (!Uri.TryCreate(candidate, UriKind.Absolute, out var uri))
            return false;

        var scheme = uri.Scheme.ToLowerInvariant() switch
        {
            "socks" or "socks5" => "socks5h",
            "socks5h" => "socks5h",
            "socks4" => "socks4",
            "socks4a" => "socks4a",
            "http" => "http",
            "https" => "https",
            _ => null
        };
        if (scheme is null)
            return false;
        if (uri.UserInfo.Length != 0 || uri.AbsolutePath != "/" || uri.Query.Length != 0 || uri.Fragment.Length != 0)
            return false;
        var host = uri.Host.Trim('[', ']');
        if (host.Length is < 1 or > 253 || uri.Port is < 1 or > 65535)
            return false;
        var formattedHost = host.Contains(':') ? $"[{host}]" : host;
        formatted = $"{scheme}://{formattedHost}:{uri.Port}";
        return true;
    }

    private static string? NormalizeAutoConfigUrl(string? raw)
    {
        if (string.IsNullOrWhiteSpace(raw))
            return null;
        return raw.Trim();
    }

    private static void SafeLog(IPlatformLog log, string level, string name, Guid correlation, IReadOnlyDictionary<string, object?> fields)
    {
        try { log.Write(level, name, correlation, fields); } catch { /* observation cannot change result */ }
    }

    internal static SystemProxySnapshot Parse(string? proxy, bool autoDetect, bool pacConfigured, string? autoConfigUrl = null)
    {
        if (proxy?.Length > 8192) throw new InvalidDataException("proxy_configuration_too_large");
        var normalizedAutoConfigUrl = NormalizeAutoConfigUrl(autoConfigUrl);
        if (normalizedAutoConfigUrl is not null &&
            (normalizedAutoConfigUrl.Length > MaxAutoConfigUrlLength || normalizedAutoConfigUrl.Any(char.IsControl)))
        {
            throw new InvalidDataException("invalid_auto_config_url");
        }
        var endpoints = new List<SystemProxyEndpoint>();
        foreach (var raw in (proxy ?? string.Empty).Split(';', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries))
        {
            var pair = raw.Split('=', 2, StringSplitOptions.TrimEntries);
            var protocol = pair.Length == 2 ? pair[0].ToLowerInvariant() : "all";
            var address = pair[^1];
            if (protocol is not ("all" or "http" or "https" or "socks"))
            {
                // Windows lists one entry per protocol, including ones no route here uses (ftp=).
                if (Uri.CheckSchemeName(protocol)) continue;
                throw new InvalidDataException("unsupported_proxy_endpoint");
            }
            if (endpoints.Count >= 8) throw new InvalidDataException("too_many_proxy_endpoints");
            if (!Uri.TryCreate(address.Contains("://", StringComparison.Ordinal) ? address : "http://" + address, UriKind.Absolute, out var uri)
                || uri.Scheme is not ("http" or "https" or "socks" or "socks4" or "socks5")
                || uri.UserInfo.Length != 0 || uri.AbsolutePath != "/" || uri.Query.Length != 0 || uri.Fragment.Length != 0
                || uri.Host.Length is < 1 or > 253 || uri.Port is < 1 or > 65535)
                throw new InvalidDataException("invalid_proxy_endpoint");
            endpoints.Add(new(protocol, uri.Host.Trim('[', ']'), checked((ushort)uri.Port)));
        }
        return new(autoDetect, pacConfigured || normalizedAutoConfigUrl is not null, endpoints.ToArray(), normalizedAutoConfigUrl);
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct NativeConfiguration
    {
        [MarshalAs(UnmanagedType.Bool)] public bool AutoDetect;
        public IntPtr AutoConfigUrl;
        public IntPtr Proxy;
        public IntPtr ProxyBypass;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct WinHttpAutoProxyOptions
    {
        public uint Flags;
        public uint AutoDetectFlags;
        [MarshalAs(UnmanagedType.LPWStr)] public string? AutoConfigUrl;
        public IntPtr ReservedPointer;
        public uint ReservedDword;
        [MarshalAs(UnmanagedType.Bool)] public bool AutoLogonIfChallenged;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct WinHttpProxyInfo
    {
        public uint AccessType;
        public IntPtr Proxy;
        public IntPtr ProxyBypass;
    }

    [DllImport("winhttp.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool WinHttpGetIEProxyConfigForCurrentUser(out NativeConfiguration configuration);

    private sealed class WinHttpSession : SafeHandleZeroOrMinusOneIsInvalid
    {
        private WinHttpSession() : base(true) { }
        protected override bool ReleaseHandle() => WinHttpCloseHandle(handle);
    }

    [DllImport("winhttp.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern WinHttpSession WinHttpOpen(
        string? agent,
        uint accessType,
        string? proxy,
        string? proxyBypass,
        uint flags);

    [DllImport("winhttp.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool WinHttpGetProxyForUrl(
        WinHttpSession session,
        string url,
        ref WinHttpAutoProxyOptions autoProxyOptions,
        out WinHttpProxyInfo proxyInfo);

    [DllImport("winhttp.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool WinHttpCloseHandle(IntPtr handle);

    [DllImport("kernel32.dll")]
    private static extern IntPtr GlobalFree(IntPtr memory);
}
