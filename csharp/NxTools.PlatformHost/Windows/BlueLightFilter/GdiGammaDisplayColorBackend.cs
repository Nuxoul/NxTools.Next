using System.Runtime.InteropServices;

namespace NxTools.PlatformHost.Windows.BlueLightFilter;

/// <summary>
/// Fallback Windows display color backend using per-monitor GDI gamma ramps.
/// Captures each touched display's original ramp before first write and restores it on reset.
/// </summary>
internal sealed class GdiGammaDisplayColorBackend : IDisplayColorBackend
{
    private const uint DisplayDeviceAttachedToDesktop = 0x0000_0001;
    private const uint DisplayDeviceMirroringDriver = 0x0000_0008;

    private readonly Dictionary<string, ushort[]> _originalRamps = new(StringComparer.OrdinalIgnoreCase);

    public string BackendKind => "gdi_gamma";

    public DisplayColorResult Apply(int kelvin)
    {
        var devices = EnumerateActiveDisplayDevices();
        if (devices.Count == 0)
        {
            return DisplayColorResult.Fail("gdi_no_active_displays");
        }

        var appliedCount = 0;
        var lastError = 0;
        foreach (var deviceName in devices)
        {
            var hdc = CreateDCW("DISPLAY", deviceName, null, IntPtr.Zero);
            if (hdc == IntPtr.Zero)
            {
                lastError = Marshal.GetLastPInvokeError();
                continue;
            }

            try
            {
                if (!_originalRamps.TryGetValue(deviceName, out var baseline))
                {
                    var captured = new ushort[3 * 256];
                    if (GetDeviceGammaRamp(hdc, captured))
                    {
                        baseline = captured;
                        _originalRamps[deviceName] = captured;
                    }
                    else
                    {
                        baseline = ColorTemperatureMath.BuildGammaRamp(BlueLightFilterContract.MaxKelvin);
                        _originalRamps[deviceName] = baseline;
                    }
                }

                var ramp = ColorTemperatureMath.BuildGammaRamp(kelvin, baseline);
                Marshal.SetLastPInvokeError(0);
                if (SetDeviceGammaRamp(hdc, ramp))
                {
                    appliedCount++;
                }
                else
                {
                    lastError = Marshal.GetLastPInvokeError();
                }
            }
            finally
            {
                _ = DeleteDC(hdc);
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
            return DisplayColorResult.Ok();
        }

        var firstError = 0;
        var failed = false;
        foreach (var (deviceName, originalRamp) in _originalRamps)
        {
            var hdc = CreateDCW("DISPLAY", deviceName, null, IntPtr.Zero);
            if (hdc == IntPtr.Zero)
            {
                failed = true;
                if (firstError == 0) firstError = Marshal.GetLastPInvokeError();
                continue;
            }

            try
            {
                Marshal.SetLastPInvokeError(0);
                if (!SetDeviceGammaRamp(hdc, originalRamp))
                {
                    failed = true;
                    if (firstError == 0) firstError = Marshal.GetLastPInvokeError();
                }
            }
            finally
            {
                _ = DeleteDC(hdc);
            }
        }

        _originalRamps.Clear();
        return failed
            ? DisplayColorResult.Fail("gdi_restore_gamma_ramp_failed", firstError)
            : DisplayColorResult.Ok();
    }

    private static List<string> EnumerateActiveDisplayDevices()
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

    [DllImport("gdi32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetDeviceGammaRamp(IntPtr hdc, [Out] ushort[] lpRamp);

    [DllImport("gdi32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetDeviceGammaRamp(IntPtr hdc, [In] ushort[] lpRamp);
}
