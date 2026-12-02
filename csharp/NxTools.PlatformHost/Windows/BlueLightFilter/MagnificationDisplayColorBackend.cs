using System.Runtime.InteropServices;

namespace NxTools.PlatformHost.Windows.BlueLightFilter;

/// <summary>
/// Primary Windows display color backend using the documented Magnification API
/// (<c>MagInitialize</c> / <c>MagSetFullscreenColorEffect</c> / <c>MagUninitialize</c>).
/// Covers the complete 2000 K..6500 K range without registry edits.
/// </summary>
internal sealed class MagnificationDisplayColorBackend : IDisplayColorBackend
{
    private bool _initialized;

    public string BackendKind => "magnification";

    public DisplayColorResult Apply(int kelvin)
    {
        try
        {
            if (!_initialized)
            {
                Marshal.SetLastPInvokeError(0);
                if (!MagInitialize())
                {
                    var err = Marshal.GetLastPInvokeError();
                    return DisplayColorResult.Fail("mag_initialize_failed", err);
                }
                _initialized = true;
            }

            var effect = new MagColorEffect
            {
                Transform = ColorTemperatureMath.BuildMagnificationMatrix(kelvin)
            };
            Marshal.SetLastPInvokeError(0);
            if (!MagSetFullscreenColorEffect(ref effect))
            {
                var err = Marshal.GetLastPInvokeError();
                return DisplayColorResult.Fail("mag_set_effect_failed", err);
            }
            return DisplayColorResult.Ok();
        }
        catch (Exception ex) when (ex is DllNotFoundException or EntryPointNotFoundException or BadImageFormatException)
        {
            return DisplayColorResult.Fail("mag_unavailable", ex.HResult);
        }
    }

    public DisplayColorResult Reset()
    {
        if (!_initialized)
        {
            return DisplayColorResult.Ok();
        }

        var firstError = 0;
        string? firstReason = null;
        try
        {
            var identity = new MagColorEffect
            {
                Transform = ColorTemperatureMath.IdentityMagnificationMatrix()
            };
            Marshal.SetLastPInvokeError(0);
            if (!MagSetFullscreenColorEffect(ref identity))
            {
                firstError = Marshal.GetLastPInvokeError();
                firstReason = "mag_reset_effect_failed";
            }

            Marshal.SetLastPInvokeError(0);
            if (!MagUninitialize() && firstReason is null)
            {
                firstError = Marshal.GetLastPInvokeError();
                firstReason = "mag_uninitialize_failed";
            }
        }
        catch (Exception ex) when (ex is DllNotFoundException or EntryPointNotFoundException or BadImageFormatException)
        {
            firstReason ??= "mag_unavailable";
            firstError = firstError == 0 ? ex.HResult : firstError;
        }
        finally
        {
            _initialized = false;
        }

        return firstReason is null
            ? DisplayColorResult.Ok()
            : DisplayColorResult.Fail(firstReason, firstError);
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct MagColorEffect
    {
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 25)]
        public float[] Transform;
    }

    [DllImport("Magnification.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool MagInitialize();

    [DllImport("Magnification.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool MagUninitialize();

    [DllImport("Magnification.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool MagSetFullscreenColorEffect(ref MagColorEffect pEffect);
}
