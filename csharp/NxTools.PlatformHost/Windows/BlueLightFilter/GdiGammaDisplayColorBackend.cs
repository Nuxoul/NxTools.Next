using System.Runtime.InteropServices;
using System.Text.Json;

namespace NxTools.PlatformHost.Windows.BlueLightFilter;

internal interface IGdiDisplayApi
{
    IReadOnlyList<string> EnumerateActiveDisplayDevices();
    IntPtr CreateDisplayDc(string deviceName, out int lastError);
    void DeleteDc(IntPtr hdc);
    bool GetDeviceGammaRamp(IntPtr hdc, ushort[] ramp);
    bool SetDeviceGammaRamp(IntPtr hdc, ushort[] ramp, out int lastError);
}

/// <summary>
/// Fallback Windows display color backend using per-monitor GDI gamma ramps.
/// Atomically persists each touched display's original ramp before first write so crash restarts
/// never capture a tinted ramp as baseline, skips unplugged displays on reset, and deletes the
/// persisted baseline after a clean restore.
/// </summary>
internal sealed class GdiGammaDisplayColorBackend : IDisplayColorBackend
{
    private const int RampEntryCount = 3 * 256;
    private const int BaselineSchemaVersion = 1;

    private readonly IGdiDisplayApi _api;
    private readonly string _baselineFilePath;
    private readonly Dictionary<string, ushort[]> _originalRamps = new(StringComparer.OrdinalIgnoreCase);

    public static string DefaultBaselineFilePath => Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
        "NxTools",
        "blue-light-gdi-baseline.json");

    public GdiGammaDisplayColorBackend()
        : this(Win32GdiDisplayApi.Instance, DefaultBaselineFilePath)
    {
    }

    internal GdiGammaDisplayColorBackend(IGdiDisplayApi api, string baselineFilePath)
    {
        _api = api;
        _baselineFilePath = baselineFilePath;
        LoadPersistedBaselines();
    }

    public string BackendKind => "gdi_gamma";

    public static bool HasPersistedBaseline(string? baselineFilePath = null)
    {
        try
        {
            return File.Exists(baselineFilePath ?? DefaultBaselineFilePath);
        }
        catch
        {
            return false;
        }
    }

    public DisplayColorResult Apply(int kelvin)
    {
        var devices = _api.EnumerateActiveDisplayDevices();
        if (devices.Count == 0)
        {
            return DisplayColorResult.Fail("gdi_no_active_displays");
        }

        var appliedCount = 0;
        var lastError = 0;
        foreach (var deviceName in devices)
        {
            var hdc = _api.CreateDisplayDc(deviceName, out var dcError);
            if (hdc == IntPtr.Zero)
            {
                lastError = dcError;
                continue;
            }

            try
            {
                var newlyCaptured = false;
                if (!_originalRamps.TryGetValue(deviceName, out var baseline))
                {
                    var captured = new ushort[RampEntryCount];
                    baseline = _api.GetDeviceGammaRamp(hdc, captured)
                        ? captured
                        : ColorTemperatureMath.BuildGammaRamp(BlueLightFilterContract.MaxKelvin);
                    _originalRamps[deviceName] = baseline;
                    PersistBaselines();
                    newlyCaptured = true;
                }

                var ramp = ColorTemperatureMath.BuildGammaRamp(kelvin, baseline);
                if (_api.SetDeviceGammaRamp(hdc, ramp, out var setError))
                {
                    appliedCount++;
                }
                else
                {
                    lastError = setError;
                    if (newlyCaptured)
                    {
                        _originalRamps.Remove(deviceName);
                        if (_originalRamps.Count == 0)
                        {
                            DeleteBaselineFile();
                        }
                        else
                        {
                            PersistBaselines();
                        }
                    }
                }
            }
            finally
            {
                _api.DeleteDc(hdc);
            }
        }

        return appliedCount > 0
            ? DisplayColorResult.Ok()
            : DisplayColorResult.Fail("gdi_set_gamma_ramp_failed", lastError);
    }

    public DisplayColorResult Reset()
    {
        if (_originalRamps.Count == 0)
        {
            DeleteBaselineFile();
            return DisplayColorResult.Ok();
        }

        var activeDevices = new HashSet<string>(_api.EnumerateActiveDisplayDevices(), StringComparer.OrdinalIgnoreCase);
        var remainingFailed = new Dictionary<string, ushort[]>(StringComparer.OrdinalIgnoreCase);
        var firstError = 0;
        var failed = false;

        foreach (var (deviceName, originalRamp) in _originalRamps)
        {
            if (!activeDevices.Contains(deviceName))
            {
                // Unplugged or detached displays have no active DC to restore; skip cleanly.
                continue;
            }

            var hdc = _api.CreateDisplayDc(deviceName, out var dcError);
            if (hdc == IntPtr.Zero)
            {
                failed = true;
                if (firstError == 0) firstError = dcError;
                remainingFailed[deviceName] = originalRamp;
                continue;
            }

            try
            {
                if (!_api.SetDeviceGammaRamp(hdc, originalRamp, out var setError))
                {
                    failed = true;
                    if (firstError == 0) firstError = setError;
                    remainingFailed[deviceName] = originalRamp;
                }
            }
            finally
            {
                _api.DeleteDc(hdc);
            }
        }

        _originalRamps.Clear();
        if (!failed)
        {
            DeleteBaselineFile();
            return DisplayColorResult.Ok();
        }

        foreach (var (deviceName, originalRamp) in remainingFailed)
        {
            _originalRamps[deviceName] = originalRamp;
        }
        PersistBaselines();
        return DisplayColorResult.Fail("gdi_restore_gamma_ramp_failed", firstError);
    }

    private void LoadPersistedBaselines()
    {
        if (string.IsNullOrWhiteSpace(_baselineFilePath))
        {
            return;
        }

        try
        {
            if (!File.Exists(_baselineFilePath))
            {
                return;
            }

            var json = File.ReadAllText(_baselineFilePath);
            var doc = JsonSerializer.Deserialize<PersistedBaselineDocument>(json);
            if (doc?.Version != BaselineSchemaVersion || doc.Ramps is null)
            {
                return;
            }

            foreach (var (deviceName, ramp) in doc.Ramps)
            {
                if (!string.IsNullOrWhiteSpace(deviceName) && ramp is { Length: RampEntryCount })
                {
                    _originalRamps[deviceName] = (ushort[])ramp.Clone();
                }
            }
        }
        catch
        {
            // Corrupted or unreadable baseline file must never crash display color recovery.
        }
    }

    private void PersistBaselines()
    {
        if (string.IsNullOrWhiteSpace(_baselineFilePath) || _originalRamps.Count == 0)
        {
            return;
        }

        string? tempPath = null;
        try
        {
            var directory = Path.GetDirectoryName(_baselineFilePath);
            if (!string.IsNullOrEmpty(directory))
            {
                Directory.CreateDirectory(directory);
            }

            var doc = new PersistedBaselineDocument
            {
                Version = BaselineSchemaVersion,
                Ramps = new Dictionary<string, ushort[]>(_originalRamps, StringComparer.OrdinalIgnoreCase)
            };
            var payload = JsonSerializer.SerializeToUtf8Bytes(doc);
            tempPath = $"{_baselineFilePath}.{Guid.NewGuid():N}.tmp";
            File.WriteAllBytes(tempPath, payload);
            File.Move(tempPath, _baselineFilePath, overwrite: true);
            tempPath = null;
        }
        catch
        {
            if (tempPath is not null)
            {
                try { File.Delete(tempPath); } catch { }
            }
        }
    }

    private void DeleteBaselineFile()
    {
        if (string.IsNullOrWhiteSpace(_baselineFilePath))
        {
            return;
        }

        try
        {
            if (File.Exists(_baselineFilePath))
            {
                File.Delete(_baselineFilePath);
            }
        }
        catch
        {
        }
    }

    private sealed class PersistedBaselineDocument
    {
        public int Version { get; set; }
        public Dictionary<string, ushort[]>? Ramps { get; set; }
    }

    private sealed class Win32GdiDisplayApi : IGdiDisplayApi
    {
        private const uint DisplayDeviceAttachedToDesktop = 0x0000_0001;
        private const uint DisplayDeviceMirroringDriver = 0x0000_0008;

        public static Win32GdiDisplayApi Instance { get; } = new();

        public IReadOnlyList<string> EnumerateActiveDisplayDevices()
        {
            var result = new List<string>();
            for (uint index = 0; index < 32; index++)
            {
                var device = new DisplayDeviceW { Cb = (uint)Marshal.SizeOf<DisplayDeviceW>() };
                if (!EnumDisplayDevicesW(null, index, ref device, 0))
                {
                    break;
                }

                if ((device.StateFlags & DisplayDeviceAttachedToDesktop) == 0 ||
                    (device.StateFlags & DisplayDeviceMirroringDriver) != 0)
                {
                    continue;
                }

                if (!string.IsNullOrWhiteSpace(device.DeviceName))
                {
                    result.Add(device.DeviceName);
                }
            }
            return result;
        }

        public IntPtr CreateDisplayDc(string deviceName, out int lastError)
        {
            Marshal.SetLastPInvokeError(0);
            var hdc = CreateDCW("DISPLAY", deviceName, null, IntPtr.Zero);
            lastError = hdc == IntPtr.Zero ? Marshal.GetLastPInvokeError() : 0;
            return hdc;
        }

        public void DeleteDc(IntPtr hdc) => _ = DeleteDC(hdc);

        public bool GetDeviceGammaRamp(IntPtr hdc, ushort[] ramp) =>
            NativeGetDeviceGammaRamp(hdc, ramp);

        public bool SetDeviceGammaRamp(IntPtr hdc, ushort[] ramp, out int lastError)
        {
            Marshal.SetLastPInvokeError(0);
            var ok = NativeSetDeviceGammaRamp(hdc, ramp);
            lastError = ok ? 0 : Marshal.GetLastPInvokeError();
            return ok;
        }

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        private struct DisplayDeviceW
        {
            public uint Cb;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)]
            public string DeviceName;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)]
            public string DeviceString;
            public uint StateFlags;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)]
            public string DeviceID;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)]
            public string DeviceKey;
        }

        [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool EnumDisplayDevicesW(
            string? lpDevice,
            uint iDevNum,
            ref DisplayDeviceW lpDisplayDevice,
            uint dwFlags);

        [DllImport("gdi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern IntPtr CreateDCW(
            string? lpszDriver,
            string? lpszDevice,
            string? lpszOutput,
            IntPtr lpInitData);

        [DllImport("gdi32.dll", SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool DeleteDC(IntPtr hdc);

        [DllImport("gdi32.dll", EntryPoint = "GetDeviceGammaRamp", SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool NativeGetDeviceGammaRamp(IntPtr hdc, [Out] ushort[] lpRamp);

        [DllImport("gdi32.dll", EntryPoint = "SetDeviceGammaRamp", SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool NativeSetDeviceGammaRamp(IntPtr hdc, [In] ushort[] lpRamp);
    }
}
