namespace NxTools.PlatformHost.Windows.BlueLightFilter;

internal readonly record struct RgbMultipliers(float R, float G, float B)
{
    public static RgbMultipliers Identity => new(1f, 1f, 1f);
}

/// <summary>
/// Deterministic blackbody Kelvin-to-RGB conversion normalized so 6500 K is exact identity (1, 1, 1).
/// Mirrors <c>nxtools_core::blue_light_filter::kelvin_to_rgb_multipliers</c>.
/// </summary>
internal static class ColorTemperatureMath
{
    private static readonly (double R, double G, double B) Reference6500 =
        RawTannerHelland(BlueLightFilterContract.MaxKelvin);

    public static RgbMultipliers ComputeRgbMultipliers(int kelvin)
    {
        var clamped = Math.Clamp(kelvin, BlueLightFilterContract.MinKelvin, BlueLightFilterContract.MaxKelvin);
        if (clamped == BlueLightFilterContract.MaxKelvin)
        {
            return RgbMultipliers.Identity;
        }

        var (r, g, b) = RawTannerHelland(clamped);
        return new RgbMultipliers(
            (float)r,
            (float)Math.Clamp(g / Reference6500.G, 0.0, 1.0),
            (float)Math.Clamp(b / Reference6500.B, 0.0, 1.0));
    }

    public static float[] BuildMagnificationMatrix(int kelvin)
    {
        var rgb = ComputeRgbMultipliers(kelvin);
        return
        [
            rgb.R, 0f,    0f,    0f, 0f,
            0f,    rgb.G, 0f,    0f, 0f,
            0f,    0f,    rgb.B, 0f, 0f,
            0f,    0f,    0f,    1f, 0f,
            0f,    0f,    0f,    0f, 1f
        ];
    }

    public static float[] IdentityMagnificationMatrix() =>
    [
        1f, 0f, 0f, 0f, 0f,
        0f, 1f, 0f, 0f, 0f,
        0f, 0f, 1f, 0f, 0f,
        0f, 0f, 0f, 1f, 0f,
        0f, 0f, 0f, 0f, 1f
    ];

    /// <summary>
    /// Builds a 3x256 GDI gamma ramp scaled from an optional captured baseline ramp.
    /// </summary>
    public static ushort[] BuildGammaRamp(int kelvin, ushort[]? baselineRamp = null)
    {
        var rgb = ComputeRgbMultipliers(kelvin);
        var ramp = new ushort[3 * 256];
        var useBaseline = baselineRamp is { Length: 3 * 256 };
        for (var i = 0; i < 256; i++)
        {
            var baseR = useBaseline ? baselineRamp![i] : i * 257;
            var baseG = useBaseline ? baselineRamp![256 + i] : i * 257;
            var baseB = useBaseline ? baselineRamp![512 + i] : i * 257;
            ramp[i] = (ushort)Math.Clamp((int)Math.Round(baseR * rgb.R), 0, 65535);
            ramp[256 + i] = (ushort)Math.Clamp((int)Math.Round(baseG * rgb.G), 0, 65535);
            ramp[512 + i] = (ushort)Math.Clamp((int)Math.Round(baseB * rgb.B), 0, 65535);
        }
        return ramp;
    }

    private static (double R, double G, double B) RawTannerHelland(double kelvin)
    {
        var t = kelvin / 100.0;
        const double r = 1.0;
        var g = Math.Clamp((99.470_802_586_1 * Math.Log(t) - 161.119_568_166_1) / 255.0, 0.0, 1.0);
        var b = t <= 19.0
            ? 0.0
            : Math.Clamp((138.517_731_223_1 * Math.Log(t - 10.0) - 305.044_792_730_7) / 255.0, 0.0, 1.0);
        return (r, g, b);
    }
}
