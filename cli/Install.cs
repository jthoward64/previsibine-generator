// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using Mutagen.Bethesda.Plugins;

namespace Pvb;

/// <summary>The folders the game's files are in, each laid over the ones before it.</summary>
public sealed class Install
{
    private readonly Dictionary<ModKey, string> _plugins = [];

    /// <param name="name">What messages call it.</param>
    /// <param name="folders">The game's own data folder first.</param>
    /// <param name="pluginsTxt">Null to load every plugin.</param>
    /// <param name="over">A folder laid over all others, whose plugins load last.</param>
    public Install(string name, IReadOnlyList<string> folders, string? pluginsTxt, string? over = null)
    {
        (Name, PluginsTxt) = (name, pluginsTxt);
        Folders = over is null ? folders : [.. folders, over];
        foreach (var folder in folders)
        {
            Add(folder);
        }
        var below = _plugins.Keys.ToHashSet();
        if (over is not null)
        {
            Add(over);
        }
        Last = _plugins.Keys.Where(p => !below.Contains(p)).ToHashSet();
    }

    public string Name { get; }

    public IReadOnlyList<string> Folders { get; }

    public string? PluginsTxt { get; }

    /// <summary>The file of each plugin.</summary>
    public IReadOnlyDictionary<ModKey, string> Plugins => _plugins;

    /// <summary>Plugins that only the folder laid over all others has.</summary>
    public IReadOnlySet<ModKey> Last { get; }

    /// <summary>The game's list of Creation Club plugins, which can be missing.</summary>
    public string Ccc => Path.Combine(Path.GetDirectoryName(Path.TrimEndingDirectorySeparator(Path.GetFullPath(Folders[0])))!, "Fallout4.ccc");

    private void Add(string folder)
    {
        foreach (var file in Directory.EnumerateFiles(folder).Where(f => Path.GetExtension(f).ToLowerInvariant() is ".esm" or ".esl" or ".esp"))
        {
            _plugins[ModKey.FromFileName(Path.GetFileName(file))] = file;
        }
    }
}
