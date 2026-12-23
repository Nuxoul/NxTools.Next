using System.ComponentModel;
using System.Diagnostics;
using Microsoft.Win32;

namespace NxTools.PlatformHost.Windows.SelectionDot;

internal static class SelectionDotNativeActions
{
    private const string RegeditKeyPath = @"Software\Microsoft\Windows\CurrentVersion\Applets\Regedit";
    private const string RegeditLastKeyValue = "LastKey";

    internal static bool TryNormalizeRegistryPath(string rawPath, out string normalized)
    {
        normalized = string.Empty;
        if (string.IsNullOrWhiteSpace(rawPath)) return false;

        var trimmed = rawPath.Trim().Trim('"', '\'');
        if (trimmed.Length == 0 || trimmed.Length > SelectionDotContract.MaxRegistryPathChars)
            return false;
        foreach (var ch in trimmed)
        {
            if (char.IsControl(ch)) return false;
        }

        // Strip optional Chinese or English root prefix ("计算机\" or "Computer\").
        if (trimmed.StartsWith(@"计算机\", StringComparison.OrdinalIgnoreCase))
        {
            trimmed = trimmed[4..];
        }
        else if (trimmed.StartsWith(@"Computer\", StringComparison.OrdinalIgnoreCase))
        {
            trimmed = trimmed[9..];
        }

        var slash = trimmed.IndexOf('\\');
        var hive = slash >= 0 ? trimmed[..slash] : trimmed;
        var rest = slash >= 0 ? trimmed[slash..].TrimEnd('\\') : string.Empty;

        var canonicalHive = hive.ToUpperInvariant() switch
        {
            "HKCR" or "HKEY_CLASSES_ROOT" => "HKEY_CLASSES_ROOT",
            "HKCU" or "HKEY_CURRENT_USER" => "HKEY_CURRENT_USER",
            "HKLM" or "HKEY_LOCAL_MACHINE" => "HKEY_LOCAL_MACHINE",
            "HKU" or "HKEY_USERS" => "HKEY_USERS",
            "HKCC" or "HKEY_CURRENT_CONFIG" => "HKEY_CURRENT_CONFIG",
            _ => null
        };
        if (canonicalHive is null) return false;

        normalized = $"Computer\\{canonicalHive}{rest}";
        return true;
    }

    internal static WindowsCommandResult OpenRegistryPath(
        string rawPath,
        Action<string>? writeLastKey = null,
        Action? launchRegedit = null)
    {
        if (!TryNormalizeRegistryPath(rawPath, out var normalized))
        {
            return new WindowsCommandResult(false, "invalid_registry_path");
        }

        try
        {
            if (writeLastKey is not null)
            {
                writeLastKey(normalized);
            }
            else
            {
                using var key = Registry.CurrentUser.CreateSubKey(RegeditKeyPath);
                if (key is null)
                {
                    return new WindowsCommandResult(false, "registry_key_unavailable");
                }
                key.SetValue(RegeditLastKeyValue, normalized, RegistryValueKind.String);
            }

            if (launchRegedit is not null)
            {
                launchRegedit();
            }
            else
            {
                Process.Start(new ProcessStartInfo
                {
                    FileName = "regedit.exe",
                    UseShellExecute = true
                });
            }

            return new WindowsCommandResult(true);
        }
        catch (Win32Exception ex)
        {
            return new WindowsCommandResult(false, "open_registry_failed", NativeErrorCode: ex.NativeErrorCode);
        }
        catch (Exception ex)
        {
            return new WindowsCommandResult(false, "open_registry_failed", NativeErrorCode: ex.HResult);
        }
    }

    internal static WindowsCommandResult OpenBrowserUrl(
        string url,
        string? customBrowserPath,
        Func<string, string?, WindowsCommandResult>? launcher = null)
    {
        var trimmedUrl = (url ?? string.Empty).Trim();
        if (string.IsNullOrEmpty(trimmedUrl) ||
            trimmedUrl.Length > SelectionDotContract.MaxUrlBytes ||
            !(trimmedUrl.StartsWith("http://", StringComparison.OrdinalIgnoreCase) ||
              trimmedUrl.StartsWith("https://", StringComparison.OrdinalIgnoreCase)))
        {
            return new WindowsCommandResult(false, "invalid_url");
        }

        var browser = string.IsNullOrWhiteSpace(customBrowserPath) ? null : customBrowserPath.Trim();
        if (browser is not null && !IsValidCustomBrowserPath(browser))
        {
            return new WindowsCommandResult(false, "invalid_browser_path");
        }

        if (launcher is not null)
        {
            return launcher(trimmedUrl, browser);
        }

        try
        {
            if (browser is null)
            {
                Process.Start(new ProcessStartInfo
                {
                    FileName = trimmedUrl,
                    UseShellExecute = true
                });
            }
            else
            {
                if (!File.Exists(browser))
                {
                    return new WindowsCommandResult(false, "browser_not_found");
                }
                var startInfo = new ProcessStartInfo
                {
                    FileName = browser,
                    UseShellExecute = false
                };
                startInfo.ArgumentList.Add(trimmedUrl);
                Process.Start(startInfo);
            }
            return new WindowsCommandResult(true);
        }
        catch (Win32Exception ex)
        {
            return new WindowsCommandResult(false, "open_browser_failed", NativeErrorCode: ex.NativeErrorCode);
        }
        catch (Exception ex)
        {
            return new WindowsCommandResult(false, "open_browser_failed", NativeErrorCode: ex.HResult);
        }
    }

    internal static bool IsValidCustomBrowserPath(string path)
    {
        if (string.IsNullOrWhiteSpace(path)) return false;
        foreach (var ch in path)
        {
            if (char.IsControl(ch)) return false;
        }
        return Path.IsPathFullyQualified(path) &&
               path.EndsWith(".exe", StringComparison.OrdinalIgnoreCase);
    }
}
