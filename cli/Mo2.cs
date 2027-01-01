// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Text.RegularExpressions;

namespace Pvb;

/// <summary>An instance of Mod Organizer 2, read from its <c>ModOrganizer.ini</c>. What the instance hides in a mod is not left
/// out, as no file is asked for by a name that hides it.</summary>
public sealed partial class Mo2
{
    private const string Game = "Fallout 4";

    private readonly string _ini;
    private readonly string _data;
    private readonly string _mods;
    private readonly string _overwrite;
    private readonly string _profiles;
    private readonly string? _selected;

    /// <param name="ini">The <c>ModOrganizer.ini</c>, or the folder it is in.</param>
    public Mo2(string ini)
    {
        _ini = Path.GetFullPath(Directory.Exists(ini) ? Path.Combine(ini, "ModOrganizer.ini") : ini);
        var settings = new QtIni(File.ReadLines(_ini));
        string Required(string key) => settings.Get($"General/{key}") ?? throw new PvbException($"{_ini}: no {key}; start Mod Organizer 2 once");
        if (Required("gameName") is var game && game != Game)
        {
            throw new PvbException($"{_ini}: is for {game}, not {Game}");
        }
        var folder = Path.GetDirectoryName(_ini)!;
        var prefix = PrefixOf(folder);
        string Host(string path) => OperatingSystem.IsWindows() ? path.Replace('/', '\\') : HostOf(path, prefix, _ini);
        var at = settings.Get("Settings/base_directory") is { } set ? Host(set) : folder;
        string Folder(string key, string name) => settings.Get($"Settings/{key}") is { } own ? Host(own.Replace("%BASE_DIR%", at, StringComparison.Ordinal)) : Path.Combine(at, name);
        var install = Host(Required("gamePath"));
        _data = Within(install, "Data") ?? throw new PvbException($"{_ini}: no Data folder in {install}");
        (_mods, _overwrite, _profiles) = (Folder("mod_directory", "mods"), Folder("overwrite_directory", "overwrite"), Folder("profiles_directory", "profiles"));
        _selected = settings.Get("General/selected_profile");
    }

    /// <summary>The names of its profiles, by name, the one last used first.</summary>
    public IReadOnlyList<string> Profiles => !Directory.Exists(_profiles) ? [] :
        [.. Directory.EnumerateDirectories(_profiles).Where(p => File.Exists(Path.Combine(p, "modlist.txt"))).Select(p => Path.GetFileName(p))
            .OrderByDescending(p => p == _selected).ThenBy(p => p, StringComparer.OrdinalIgnoreCase)];

    /// <param name="profile">The one last used if null.</param>
    public Install Install(string? profile, string? over = null)
    {
        var profiles = Profiles;
        var name = profile is null ? profiles.FirstOrDefault() : profiles.FirstOrDefault(p => p.Equals(profile, StringComparison.OrdinalIgnoreCase));
        if (name is null)
        {
            throw new PvbException($"{_ini}: no profile{(profile is null ? "" : $" {profile}")} in {_profiles}{(profiles.Count > 0 ? $", only {string.Join(", ", profiles)}" : "")}");
        }
        var there = Path.Combine(_profiles, name);
        var plugins = Within(there, "plugins.txt") ?? throw new PvbException($"{there}: no plugins.txt; open the profile in Mod Organizer 2 once");
        return new Install($"the profile {name} of {_ini}", [_data, .. Mods(Path.Combine(there, "modlist.txt")), .. Directory.Exists(_overwrite) ? [_overwrite] : Array.Empty<string>()], plugins, over);
    }

    /// <summary>The folders of the enabled mods, the lowest priority first.</summary>
    private List<string> Mods(string list)
    {
        var folders = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        foreach (var folder in Directory.Exists(_mods) ? Directory.EnumerateDirectories(_mods) : [])
        {
            folders.TryAdd(Path.GetFileName(folder), folder);
        }
        // the file has the highest first; * is for what is in the data folder itself
        var names = File.ReadLines(list).Where(l => l.StartsWith('+')).Select(l => l[1..].Trim())
            .Where(n => !n.EndsWith("_separator", StringComparison.Ordinal) && !Backup().IsMatch(n)).Distinct(StringComparer.OrdinalIgnoreCase).ToList();
        if (names.Where(n => !folders.ContainsKey(n)).ToList() is { Count: > 0 } absent)
        {
            Console.Error.WriteLine($"enabled mods without a folder in {_mods}: {string.Join(", ", absent)}");
        }
        return [.. names.Where(folders.ContainsKey).Select(n => folders[n]).Reverse()];
    }

    /// <summary>The entry of a folder of this name in any case.</summary>
    private static string? Within(string folder, string name) => !Directory.Exists(folder) ? null :
        Directory.EnumerateFileSystemEntries(folder, name, new EnumerationOptions { MatchCasing = MatchCasing.CaseInsensitive }).FirstOrDefault();

    /// <summary>Where a path that Mod Organizer 2 wrote under Wine is on this system.</summary>
    private static string HostOf(string path, string? prefix, string ini)
    {
        path = path.Replace('\\', '/');
        if (path.Length < 2 || path[1] != ':' || !char.IsAsciiLetter(path[0]))
        {
            return path;
        }
        var (drive, rest) = (char.ToLowerInvariant(path[0]), path[2..].TrimStart('/'));
        return prefix is not null ? Path.Combine(prefix, "dosdevices", $"{drive}:", rest)
            : drive == 'z' ? $"/{rest}"
            : throw new PvbException($"{ini}: where {path} is cannot be told, as the instance is not in a Wine prefix");
    }

    /// <summary>The Wine prefix a folder is in.</summary>
    private static string? PrefixOf(string folder)
    {
        for (var at = new DirectoryInfo(folder); at is not null; at = at.Parent)
        {
            if (Directory.Exists(Path.Combine(at.FullName, "dosdevices")) && Directory.Exists(Path.Combine(at.FullName, "drive_c")))
            {
                return at.FullName;
            }
        }
        return null;
    }

    [GeneratedRegex("backup[0-9]*$", RegexOptions.CultureInvariant)]
    private static partial Regex Backup();
}
