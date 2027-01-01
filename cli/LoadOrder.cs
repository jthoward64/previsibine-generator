// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using Mutagen.Bethesda;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Mutagen.Bethesda.Plugins.Implicit;

namespace Pvb;

/// <summary>The patch to build and its parts as the data folder has them.</summary>
/// <param name="Cells">Those they have records of.</param>
public sealed record Installed(IReadOnlyList<ModKey> Plugins, IReadOnlyList<FormKey> Cells);

/// <summary>A plugin of the data folder, and whether it is loaded.</summary>
public sealed record Listed(ModKey Plugin, bool Active);

public static class LoadOrder
{
    public const string Description = """
        Load order:
          1. Fallout4.esm and the DLC masters present, in the game's fixed order
          2. the plugins Fallout4.ccc in the folder above the data folder names, in its order, if present
          3. with --plugins, the enabled (*) lines of that plugins.txt in its order; else every other plugin of
             the data folder by name
          4. those --only-plugin names, where the plugins.txt has them without a *, else last
          Of 2 and 3, masters (.esm, .esl or the master flag) come before the rest, and every plugin after its own
          masters. The patch itself is left out, with its parts.
        """;

    /// <summary>Fallout4.esm and the DLC masters, which come first whatever else is loaded.</summary>
    public static IReadOnlyCollection<ModKey> Fixed => Implicits.Get(GameRelease.Fallout4).Listings;

    /// <summary>Opens the plugins of a data folder in the order <see cref="Description"/> gives.</summary>
    /// <param name="patch">The patch to build, or null to leave none out.</param>
    /// <param name="over">A folder whose plugins load last, or where one of the same name would.</param>
    /// <param name="also">Plugins to load even if they are not enabled.</param>
    /// <returns>All lists those not loaded too, each after the plugin it follows in the plugins.txt.</returns>
    public static (List<IFallout4ModDisposableGetter> Mods, Installed Installed, IReadOnlyList<Listed> All) Open(
        string dataDir, string? pluginsTxt, ModKey? patch, string? over = null, IReadOnlySet<ModKey>? also = null)
    {
        static Dictionary<ModKey, string> In(string folder) => Directory.EnumerateFiles(folder)
            .Where(f => Path.GetExtension(f).ToLowerInvariant() is ".esm" or ".esl" or ".esp")
            .ToDictionary(f => ModKey.FromFileName(Path.GetFileName(f)));
        var present = In(dataDir);
        var laid = over is null ? [] : In(over);
        IReadOnlyList<ModKey> own = patch is { } p ? [p, .. Parts.In(dataDir, p).Values] : [];
        var installed = new List<FormKey>();
        foreach (var plugin in own)
        {
            if (!present.Remove(plugin, out var old))
            {
                continue;
            }
            using var mod = Read(plugin, old);
            installed.AddRange(Guarded(plugin, () => mod.Cells.SelectMany(b => b.SubBlocks).SelectMany(s => s.Cells).Select(c => c.FormKey)
                .Concat(mod.Worldspaces.SelectMany(w => w.SubCells).SelectMany(b => b.Items).SelectMany(s => s.Items).Select(c => c.FormKey)).ToList()));
        }
        var fixedOrder = Fixed.Where(present.ContainsKey).ToList();
        if (fixedOrder.Count == 0)
        {
            throw new PvbException($"{dataDir}: no Fallout4.esm");
        }
        var ccc = Path.Combine(Path.GetDirectoryName(Path.TrimEndingDirectorySeparator(Path.GetFullPath(dataDir)))!, "Fallout4.ccc");
        var rest = File.Exists(ccc) ? Names(File.ReadLines(ccc)).Where(present.ContainsKey).ToList() : [];
        var always = fixedOrder.Concat(rest).ToHashSet();
        IReadOnlyList<Listed> lines = pluginsTxt is null ? [] : Lines(pluginsTxt).Where(l => !own.Contains(l.Plugin)).ToList();
        if (pluginsTxt is null)
        {
            var before = rest.Count;
            rest.AddRange(present.Keys.OrderBy(k => k.FileName.String, StringComparer.OrdinalIgnoreCase).Where(k => !fixedOrder.Contains(k) && !rest.Contains(k)));
            if (rest.Count > before)
            {
                Console.Error.WriteLine($"no --plugins: reading every other plugin of {dataDir}, enabled in the game or not: {rest.Count - before}");
            }
        }
        else
        {
            var enabled = lines.Where(l => l.Active).Select(l => l.Plugin).ToHashSet();
            if (enabled.FirstOrDefault(k => !present.ContainsKey(k)) is { IsNull: false } missing)
            {
                throw new PvbException($"{pluginsTxt}: {missing} is not in {dataDir}");
            }
            var added = new HashSet<ModKey>();
            // their masters too, for those to have their own places
            for (var more = new Stack<ModKey>(also ?? new HashSet<ModKey>()); more.TryPop(out var plugin);)
            {
                if (present.TryGetValue(plugin, out var file) && !enabled.Contains(plugin) && !always.Contains(plugin) && added.Add(plugin))
                {
                    using var mod = Read(plugin, file);
                    Guarded(plugin, () => mod.ModHeader.MasterReferences.Select(m => m.Master).ToList()).ForEach(more.Push);
                }
            }
            if (added.Count > 0)
            {
                Console.Error.WriteLine($"not enabled in {pluginsTxt}, and loaded for this build: {string.Join(", ", added)}. Enable them where the patch is used, as it may need them");
            }
            rest.AddRange(lines.Select(l => l.Plugin).Where(k => enabled.Contains(k) || added.Contains(k)));
            rest.AddRange(added.Except(rest).OrderBy(k => k.FileName.String, StringComparer.OrdinalIgnoreCase).ToList());
        }

        foreach (var (plugin, file) in laid.OrderBy(p => p.Key.FileName.String, StringComparer.OrdinalIgnoreCase))
        {
            present[plugin] = file;
            if (!fixedOrder.Contains(plugin) && !rest.Contains(plugin))
            {
                rest.Add(plugin);
            }
        }

        // others are opened only as masters of these
        var opened = Each.Of(fixedOrder.Concat(rest).Distinct(), k => (Key: k, Mod: Read(k, present[k]))).ToDictionary(m => m.Key, m => m.Mod);
        IFallout4ModDisposableGetter Mod(ModKey key)
        {
            if (!opened.TryGetValue(key, out var mod))
            {
                opened[key] = mod = Read(key, present[key]);
            }
            return mod;
        }
        var order = new List<IFallout4ModDisposableGetter>();
        var placed = new HashSet<ModKey>();
        void Place(ModKey key)
        {
            if (!placed.Add(key))
            {
                return;
            }
            var mod = Mod(key);
            foreach (var master in Guarded(key, () => mod.ModHeader.MasterReferences.Select(m => m.Master).ToList()))
            {
                if (!present.ContainsKey(master))
                {
                    var hint = pluginsTxt is null ? ". If the game has this plugin disabled, choose its plugins.txt (--plugins)" : "";
                    throw new PvbException($"{key}: its master {master} is not in {dataDir}{hint}");
                }
                Place(master);
            }
            order.Add(mod);
        }
        bool IsMasterKey(ModKey key) => Guarded(key, () => IsMaster(Mod(key)));
        fixedOrder.ForEach(Place);
        rest.OrderByDescending(IsMasterKey).ToList().ForEach(Place);
        return (order, new Installed(own, installed), All());

        List<Listed> All()
        {
            var all = order.Select(m => new Listed(m.ModKey, true)).ToList();
            var at = all.FindLastIndex(l => always.Contains(l.Plugin));
            foreach (var plugin in lines.Select(l => l.Plugin).Distinct().Where(present.ContainsKey))
            {
                if (placed.Contains(plugin))
                {
                    at = all.FindIndex(l => l.Plugin == plugin);
                }
                else
                {
                    all.Insert(++at, new Listed(plugin, false));
                }
            }
            all.AddRange(present.Keys.Except(all.Select(l => l.Plugin).ToList()).OrderBy(k => k.FileName.String, StringComparer.OrdinalIgnoreCase).Select(k => new Listed(k, false)).ToList());
            return all;
        }
    }

    public static bool IsMaster(IFallout4ModGetter mod) => mod.ModKey.Type is ModType.Master or ModType.Light || mod.ModHeader.Flags.HasFlag(Fallout4ModHeader.HeaderFlag.Master);

    public static bool IsLight(IFallout4ModGetter mod) => mod.ModKey.Type is ModType.Light || mod.ModHeader.Flags.HasFlag(Fallout4ModHeader.HeaderFlag.Small);

    /// <summary>What reading a plugin's records gives, with the plugin named in the error if it cannot be read.</summary>
    public static T Guarded<T>(ModKey plugin, Func<T> read)
    {
        try
        {
            return read();
        }
        catch (Exception e) when (e is not (PvbException or IOException or UnauthorizedAccessException or OutOfMemoryException))
        {
            throw new PvbException($"{plugin}: not readable as a plugin: {e.Message}", e);
        }
    }

    private static IFallout4ModDisposableGetter Read(ModKey key, string path) => Guarded(key, () => Fallout4Mod.CreateFromBinaryOverlay(path, Fallout4Release.Fallout4));

    /// <summary>The plugins of a plugins.txt, those without a * too.</summary>
    private static IEnumerable<Listed> Lines(string pluginsTxt)
    {
        foreach (var line in File.ReadLines(pluginsTxt))
        {
            if (line.StartsWith('*'))
            {
                foreach (var plugin in Names([line[1..]]))
                {
                    yield return new Listed(plugin, true);
                }
            }
            else if (ModKey.TryFromFileName(line.Trim(), out var plugin))
            {
                yield return new Listed(plugin, false);
            }
        }
    }

    private static IEnumerable<ModKey> Names(IEnumerable<string> lines) =>
        lines.Select(l => l.Trim()).Where(l => l.Length > 0 && l[0] != '#').Select(l => ModKey.TryFromFileName(l, out var key) ? key : throw new PvbException($"not a plugin name: {l}"));
}
