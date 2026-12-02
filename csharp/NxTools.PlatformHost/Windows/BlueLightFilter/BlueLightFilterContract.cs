using System.Text.Json;
using System.Text.Json.Serialization;
using NxTools.PlatformHost.Protocol;

namespace NxTools.PlatformHost.Windows.BlueLightFilter;

internal static class BlueLightFilterContract
{
    public const string Command = "blue_light_filter";
    public const string Event = "blue_light_filter";
    public const int MinKelvin = 2000;
    public const int MaxKelvin = 6500;
    public const int MaxTransitionMs = 5_000;

    public static BlueLightFilterApplyRequest ParseCommand(ProtocolEnvelope envelope)
    {
        if (PlatformCommandParser.GetCommandName(envelope) != Command)
        {
            throw new InvalidDataException("Not a blue-light filter command.");
        }

        var data = envelope.Payload.GetProperty("data");
        var action = data.GetProperty("action").GetString();
        if (action != "apply")
        {
            throw new InvalidDataException($"Unsupported blue-light filter action '{action}'.");
        }

        foreach (var property in data.EnumerateObject())
        {
            if (property.Name is not ("action" or "active" or "kelvin" or "transition_ms" or "suppress_in_fullscreen"))
            {
                throw new InvalidDataException($"Unknown blue-light filter field '{property.Name}'.");
            }
        }

        var active = data.GetProperty("active").GetBoolean();
        var kelvin = data.GetProperty("kelvin").GetInt32();
        var transitionMs = data.GetProperty("transition_ms").GetInt32();
        var suppressInFullscreen = data.GetProperty("suppress_in_fullscreen").GetBoolean();

        if (kelvin is < MinKelvin or > MaxKelvin)
        {
            throw new InvalidDataException($"Blue-light kelvin {kelvin} is outside {MinKelvin}..{MaxKelvin}.");
        }

        if (transitionMs is < 0 or > MaxTransitionMs)
        {
            throw new InvalidDataException($"Blue-light transition_ms {transitionMs} is outside 0..{MaxTransitionMs}.");
        }

        return new BlueLightFilterApplyRequest(active, kelvin, transitionMs, suppressInFullscreen);
    }

    public static ProtocolEnvelope CreateEventEnvelope(BlueLightFilterEventPayload payload, Guid correlationId) =>
        ProtocolEnvelope.Create("platform_event", new
        {
            Event = Event,
            Data = payload
        }, correlationId);
}

internal sealed record BlueLightFilterApplyRequest(
    bool Active,
    int Kelvin,
    int TransitionMs,
    bool SuppressInFullscreen)
{
    public static BlueLightFilterApplyRequest Inactive { get; } =
        new(false, BlueLightFilterContract.MaxKelvin, 0, true);
}

internal sealed record BlueLightFilterEventPayload(
    string State,
    string Backend,
    int AppliedKelvin,
    bool FullscreenSuppressed,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    string? Reason = null,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    int? NativeErrorCode = null);
