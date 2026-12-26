// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using Mutagen.Bethesda;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Mutagen.Bethesda.Plugins.Implicit;

namespace Pvb;

public static class LoadOrder
{
    public const string Description = """
        Load order:
          1. Fallout4.esm and the DLC masters present, in the game's fixed order
          2. the plugins Fallout4.ccc in the folder above the data folder names, in its order, if present
          3. with --plugins, the enabled (*) lines of that plugins.txt in its order; else every other plugin of
             the data folder by name
          Of 2 and 3, masters (.esm, .esl or the master flag) come before the rest, and every plugin after its own
          masters. The patch itself is left out.
        """;

    /// <summary>Opens the plugins of a data folder in the order <see cref="Description"/> gives.</summary>
    public static List<IFallout4ModDisposableGetter> Open(string dataDir, string? pluginsTxt, ModKey patch)
    {
        var present = Directory.EnumerateFiles(dataDir)
            .Where(f => Path.GetExtension(f).ToLowerInvariant() is ".esm" or ".esl" or ".esp")
            .ToDictionary(f => ModKey.FromFileName(Path.GetFileName(f)));
        present.Remove(patch);
        var fixedOrder = Implicits.Get(GameRelease.Fallout4).Listings.Where(present.ContainsKey).ToList();
        if (fixedOrder.Count == 0)
        {
            throw new PvbException($"{dataDir}: no Fallout4.esm");
        }
        var ccc = Path.Combine(Path.GetDirectoryName(Path.TrimEndingDirectorySeparator(Path.GetFullPath(dataDir)))!, "Fallout4.ccc");
        var rest = File.Exists(ccc) ? Names(File.ReadLines(ccc)).Where(present.ContainsKey).ToList() : [];
        if (pluginsTxt is null)
        {
            rest.AddRange(present.Keys.OrderBy(k => k.FileName.String, StringComparer.OrdinalIgnoreCase));
        }
        else
        {
            var enabled = Names(File.ReadLines(pluginsTxt).Where(l => l.StartsWith('*')).Select(l => l[1..])).Where(k => k != patch).ToList();
            if (enabled.Find(k => !present.ContainsKey(k)) is { IsNull: false } missing)
            {
                throw new PvbException($"{pluginsTxt}: {missing} is not in {dataDir}");
            }
            rest.AddRange(enabled);
        }

        var opened = new Dictionary<ModKey, IFallout4ModDisposableGetter>();
        IFallout4ModDisposableGetter Mod(ModKey key)
        {
            if (!opened.TryGetValue(key, out var mod))
            {
                opened[key] = mod = Fallout4Mod.CreateFromBinaryOverlay(present[key], Fallout4Release.Fallout4);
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
            foreach (var master in mod.ModHeader.MasterReferences.Select(m => m.Master))
            {
                if (!present.ContainsKey(master))
                {
                    throw new PvbException($"{key}: its master {master} is not in {dataDir}");
                }
                Place(master);
            }
            order.Add(mod);
        }
        bool IsMaster(ModKey key) => key.Type is ModType.Master or ModType.Light || Mod(key).ModHeader.Flags.HasFlag(Fallout4ModHeader.HeaderFlag.Master);
        fixedOrder.ForEach(Place);
        rest.OrderByDescending(IsMaster).ToList().ForEach(Place);
        return order;
    }

    private static IEnumerable<ModKey> Names(IEnumerable<string> lines) =>
        lines.Select(l => l.Trim()).Where(l => l.Length > 0 && l[0] != '#').Select(l => ModKey.TryFromFileName(l, out var key) ? key : throw new PvbException($"not a plugin name: {l}"));
}
