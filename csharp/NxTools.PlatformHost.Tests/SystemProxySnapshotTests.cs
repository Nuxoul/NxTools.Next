using System.Text.Json;
using NxTools.PlatformHost.Diagnostics;
using NxTools.PlatformHost.Protocol;
using NxTools.PlatformHost.Windows;

namespace NxTools.PlatformHost.Tests;

// Pure parser and injected-backend fixtures: no registry/native system proxy reads, external network or credentials.
internal static class SystemProxySnapshotTests
{
    internal static Task StaticAutomaticAndInvalidConfigurations()
    {
        var direct = SystemProxySnapshotReader.Parse(null, false, false);
        Assert(direct.Endpoints.Length == 0 && !direct.AutoDetect && !direct.PacConfigured && direct.AutoConfigUrl is null, "direct config");
        var single = SystemProxySnapshotReader.Parse("127.0.0.1:7890", false, false);
        Assert(single.Endpoints.Single() == new SystemProxyEndpoint("all", "127.0.0.1", 7890), "single endpoint");
        var split = SystemProxySnapshotReader.Parse("http=proxy.test:8080;https=[::1]:8443", true, true, "http://127.0.0.1:8080/proxy.pac");
        Assert(split.AutoDetect && split.PacConfigured && split.AutoConfigUrl == "http://127.0.0.1:8080/proxy.pac" && split.Endpoints.Length == 2, "automatic flags separate from static endpoints");
        Assert(split.Endpoints[1] == new SystemProxyEndpoint("https", "::1", 8443), "IPv6 endpoint preserved");
        foreach (var invalid in new[] { "user:secret@proxy.test:80", "proxy.test:0", "proxy.test:70000", "http://proxy.test/path", new string('a', 8193) })
        {
            try { _ = SystemProxySnapshotReader.Parse(invalid, false, false); }
            catch (InvalidDataException) { continue; }
            throw new InvalidOperationException("invalid proxy config admitted");
        }
        try
        {
            _ = SystemProxySnapshotReader.Parse(null, false, true, new string('a', 2049));
            throw new InvalidOperationException("oversized auto_config_url admitted");
        }
        catch (InvalidDataException) { }
        return Task.CompletedTask;
    }

    internal static Task PacAndWinHttpProxyListParsing()
    {
        var endpoints = SystemProxySnapshotReader.ParsePacProxyList("PROXY 127.0.0.1:7890; SOCKS5 127.0.0.1:1080; DIRECT", "https", out var fallbackDirect);
        Assert(fallbackDirect, "DIRECT fallback detected");
        Assert(endpoints.SequenceEqual(["http://127.0.0.1:7890", "socks5h://127.0.0.1:1080"]), "PAC proxy list maps PROXY and SOCKS5");

        var socksIpv6 = SystemProxySnapshotReader.ParsePacProxyList("SOCKS [::1]:1081; HTTPS edge.proxy:8443", "https", out fallbackDirect);
        Assert(!fallbackDirect, "no DIRECT fallback");
        Assert(socksIpv6.SequenceEqual(["socks5h://[::1]:1081", "https://edge.proxy:8443"]), "SOCKS maps to socks5h and HTTPS preserves https");

        var perProtocol = SystemProxySnapshotReader.ParsePacProxyList("http=127.0.0.1:7890;https=127.0.0.1:7891;socks=127.0.0.1:1080", "https", out fallbackDirect);
        Assert(perProtocol.SequenceEqual(["http://127.0.0.1:7891", "socks5h://127.0.0.1:1080"]), "per-protocol https= maps to HTTP CONNECT proxy + socks5h fallback");

        var directOnly = SystemProxySnapshotReader.ParsePacProxyList("DIRECT", "http", out fallbackDirect);
        Assert(fallbackDirect && directOnly.Length == 0, "DIRECT-only PAC returns empty endpoints");

        var filteredCreds = SystemProxySnapshotReader.ParsePacProxyList("PROXY user:pw@127.0.0.1:7890; PROXY 127.0.0.1:7892", "http", out _);
        Assert(filteredCreds.SequenceEqual(["http://127.0.0.1:7892"]), "credentialed proxy endpoint is rejected");
        return Task.CompletedTask;
    }

    internal static Task ResolveForUrlWireValidationAndWinHttpFallback()
    {
        var validJson = """{"protocol_version":1,"id":"00000000-0000-0000-0000-000000000001","type":"platform_command","payload":{"command":"resolve_system_proxy_for_url","data":{"target_url":"https://example.com/file.zip"}}}""";
        var validEnvelope = JsonSerializer.Deserialize<ProtocolEnvelope>(validJson, JsonDefaults.Options)!;
        var parsedCommand = PlatformCommandParser.ParseResolveSystemProxyForUrl(validEnvelope);
        Assert(parsedCommand.TargetUrl == "https://example.com/file.zip", "command target_url parsed");

        var extraFieldJson = """{"protocol_version":1,"id":"00000000-0000-0000-0000-000000000002","type":"platform_command","payload":{"command":"resolve_system_proxy_for_url","data":{"target_url":"https://example.com","extra":true}}}""";
        var extraEnvelope = JsonSerializer.Deserialize<ProtocolEnvelope>(extraFieldJson, JsonDefaults.Options)!;
        try
        {
            _ = PlatformCommandParser.ParseResolveSystemProxyForUrl(extraEnvelope);
            throw new InvalidOperationException("extra field in resolve_system_proxy_for_url admitted");
        }
        catch (InvalidDataException) { }

        var log = new RecordingLog();
        var correlation = Guid.NewGuid();

        // 1. Invalid URL rejected with native error 87
        var invalidResult = SystemProxySnapshotReader.ResolveForUrlWithBackend(
            new ResolveSystemProxyForUrlCommand("file:///C:/secret.pac"),
            correlation,
            log,
            () => new SystemIeProxyConfig(false, null, null, null),
            (_, _, _) => throw new InvalidOperationException("must not invoke WinHTTP for invalid URL"));
        Assert(!invalidResult.Success && invalidResult.Error == "invalid_target_url" && invalidResult.NativeErrorCode == 87, "invalid scheme rejected");

        // 2. Explicit AutoConfigURL takes pac_url route and maps SOCKS5 to socks5h
        var pacResult = SystemProxySnapshotReader.ResolveForUrlWithBackend(
            new ResolveSystemProxyForUrlCommand("https://example.com/archive.zip"),
            correlation,
            log,
            () => new SystemIeProxyConfig(true, "http://127.0.0.1:8080/proxy.pac", null, null),
            (_, useAutoDetect, pacUrl) =>
            {
                Assert(!useAutoDetect && pacUrl == "http://127.0.0.1:8080/proxy.pac", "AutoConfigURL evaluated before WPAD");
                return new WinHttpPacOutcome(true, 3, "SOCKS5 127.0.0.1:1080; DIRECT", null, 0);
            });
        Assert(pacResult.Success && pacResult.Data is not null, "PAC resolution succeeded");
        using (var doc = JsonDocument.Parse(pacResult.Data!))
        {
            Assert(doc.RootElement.GetProperty("decision").GetString() == "proxy", "PAC decision proxy");
            Assert(doc.RootElement.GetProperty("source").GetString() == "pac_url", "PAC source pac_url");
            Assert(doc.RootElement.GetProperty("fallback_direct").GetBoolean(), "PAC fallback_direct true");
            Assert(doc.RootElement.GetProperty("endpoints")[0].GetString() == "socks5h://127.0.0.1:1080", "SOCKS5 mapped to socks5h");
        }

        // 3. WPAD auto-detect resolves when AutoConfigURL is absent
        var wpadResult = SystemProxySnapshotReader.ResolveForUrlWithBackend(
            new ResolveSystemProxyForUrlCommand("https://example.com/file.bin"),
            correlation,
            log,
            () => new SystemIeProxyConfig(true, null, null, null),
            (_, useAutoDetect, _) =>
            {
                Assert(useAutoDetect, "WPAD auto-detect invoked");
                return new WinHttpPacOutcome(true, 1, null, null, 0);
            });
        Assert(wpadResult.Success && wpadResult.Data is not null, "WPAD direct succeeded");
        using (var doc = JsonDocument.Parse(wpadResult.Data!))
        {
            Assert(doc.RootElement.GetProperty("decision").GetString() == "direct", "WPAD direct decision");
            Assert(doc.RootElement.GetProperty("source").GetString() == "wpad", "WPAD source");
        }

        // 4. WinHTTP failure (12180 / 12166) falls back cleanly to static proxy or direct
        var fallbackStaticResult = SystemProxySnapshotReader.ResolveForUrlWithBackend(
            new ResolveSystemProxyForUrlCommand("https://example.com/file.bin"),
            correlation,
            log,
            () => new SystemIeProxyConfig(true, "http://127.0.0.1:9999/bad.pac", "127.0.0.1:7890", "<local>;*.corp.local"),
            (_, _, _) => new WinHttpPacOutcome(false, 1, null, null, 12180));
        Assert(fallbackStaticResult.Success && fallbackStaticResult.Data is not null, "fallback to static succeeded");
        using (var doc = JsonDocument.Parse(fallbackStaticResult.Data!))
        {
            Assert(doc.RootElement.GetProperty("decision").GetString() == "proxy", "fallback static decision");
            Assert(doc.RootElement.GetProperty("source").GetString() == "static", "fallback static source");
            Assert(doc.RootElement.GetProperty("fallback_direct").GetBoolean(), "fallback_direct notes prior PAC failure");
            Assert(doc.RootElement.GetProperty("endpoints")[0].GetString() == "http://127.0.0.1:7890", "static endpoint");
        }

        var bypassedResult = SystemProxySnapshotReader.ResolveForUrlWithBackend(
            new ResolveSystemProxyForUrlCommand("https://git.corp.local/repo.git"),
            correlation,
            log,
            () => new SystemIeProxyConfig(false, null, "127.0.0.1:7890", "<local>;*.corp.local"),
            (_, _, _) => throw new InvalidOperationException("must not call WinHTTP when PAC/WPAD disabled"));
        Assert(bypassedResult.Success && bypassedResult.Data is not null, "bypassed host succeeded");
        using (var doc = JsonDocument.Parse(bypassedResult.Data!))
        {
            Assert(doc.RootElement.GetProperty("decision").GetString() == "direct", "bypassed host resolves direct");
            Assert(doc.RootElement.GetProperty("source").GetString() == "direct", "bypassed host source direct");
        }

        Assert(log.Events.Any(e => e.EventName == "system_proxy.resolve_pac" && e.Fields.TryGetValue("native_error_code", out var err) && Equals(err, 12180)),
            "WinHTTP native error code 12180 logged without secrets");
        return Task.CompletedTask;
    }

    private sealed class RecordingLog : IPlatformLog
    {
        public List<(string Level, string EventName, Guid? CorrelationId, IReadOnlyDictionary<string, object?> Fields)> Events { get; } = [];
        public void Write(string level, string eventName, Guid? correlationId = null, IReadOnlyDictionary<string, object?>? fields = null) =>
            Events.Add((level, eventName, correlationId, fields ?? new Dictionary<string, object?>()));
    }

    private static void Assert(bool value, string reason) { if (!value) throw new InvalidOperationException(reason); }
}
