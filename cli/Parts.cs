// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Globalization;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;

namespace Pvb;

/// <summary>An interior or an exterior cluster, with the plugins that what is built of it can name.</summary>
/// <param name="Combinable">References that can go in its combined meshes.</param>
public sealed record Unit(CellVersions? Interior, (WorldspaceVersions World, (int X, int Y) Centre) Cluster, IReadOnlySet<ModKey> Plugins, int Combinable)
{
    public override string ToString() => Interior?.ToString() ?? $"{Cluster.World.Winner.EditorID} {Cluster.Centre.X},{Cluster.Centre.Y}";
}

/// <summary>The patches of a run that needs more than one: the first has the name asked for, others that and a number, and a note in
/// their header of what they are part of.</summary>
public static class Parts
{
    /// <summary>A <c>.csg</c> holds 4 GiB, and a reference takes up to 3.7 KB of it over a large area.</summary>
    private const int MostCombinable = 1_000_000;

    public static ModKey Name(ModKey patch, int number) => number == 1 ? patch : new ModKey($"{patch.Name} {number}", patch.Type);

    /// <summary>Null for the first.</summary>
    public static string? Note(ModKey patch, int number) => number == 1 ? null : $"Part {number} of {patch}";

    /// <summary>The number that <see cref="Name"/> gives a name for, or null.</summary>
    public static int? NumberOf(ModKey name, ModKey patch) =>
        name == patch ? 1
        : name.Name.StartsWith($"{patch.Name} ", StringComparison.OrdinalIgnoreCase)
            && int.TryParse(name.Name.AsSpan(patch.Name.Length + 1), NumberStyles.None, CultureInfo.InvariantCulture, out var number)
            && number > 1 && name == Name(patch, number) ? number
        : null;

    /// <summary>The parts of <paramref name="patch"/> in a folder but the first, by number.</summary>
    public static SortedDictionary<int, ModKey> In(string folder, ModKey patch)
    {
        var parts = new SortedDictionary<int, ModKey>();
        foreach (var file in Directory.EnumerateFiles(folder, $"*{Path.GetExtension(patch.FileName)}", new EnumerationOptions { MatchCasing = MatchCasing.CaseInsensitive }))
        {
            if (ModKey.TryFromFileName(Path.GetFileName(file), out var key)
                && NumberOf(key, patch) is > 1 and var number
                && NoteOf(key, file) is { } note && note.Equals(Note(patch, number), StringComparison.OrdinalIgnoreCase))
            {
                parts[number] = key;
            }
        }
        return parts;
    }

    /// <summary>The units of each patch: as few patches as are found to hold them, a worldspace in one where it fits.</summary>
    public static List<List<Unit>> Of(IReadOnlyList<Unit> units)
    {
        if (units.FirstOrDefault(u => !Fits(u.Plugins, 0)) is { } large)
        {
            throw new PvbException($"{large} alone would need {WithFixed(large.Plugins).Count} masters, and a patch can have at most {Forms.Most}");
        }
        var blocks = units.Where(u => u.Interior is not null).Select(u => new List<Unit> { u })
            .Concat(units.Where(u => u.Interior is null).GroupBy(u => u.Cluster.World).SelectMany(w => Split([.. w])))
            .Select(b => new Block(b))
            .OrderByDescending(b => b.Plugins.Count).ThenByDescending(b => b.Combinable);
        var patches = new List<Block>();
        foreach (var block in blocks)
        {
            var into = patches.Where(p => Fits(p.Plugins.Union(block.Plugins), p.Combinable + block.Combinable)).MinBy(p => block.Plugins.Count(k => !p.Plugins.Contains(k)));
            if (into is null)
            {
                patches.Add(block);
            }
            else
            {
                into.Add(block);
            }
        }
        var order = units.Select((u, i) => (u, i)).ToDictionary(u => u.u, u => u.i);
        return patches.Select(p => p.Units.OrderBy(u => order[u]).ToList()).ToList();
    }

    /// <summary>Clusters of a worldspace, halved across the longer side until each part fits.</summary>
    private static IEnumerable<List<Unit>> Split(List<Unit> clusters)
    {
        var block = new Block(clusters);
        if (clusters.Count == 1 || Fits(block.Plugins, block.Combinable))
        {
            return [clusters];
        }
        var (xs, ys) = (clusters.Select(c => c.Cluster.Centre.X).ToList(), clusters.Select(c => c.Cluster.Centre.Y).ToList());
        var wide = xs.Max() - xs.Min() >= ys.Max() - ys.Min();
        var sorted = clusters.OrderBy(c => wide ? c.Cluster.Centre : (c.Cluster.Centre.Y, c.Cluster.Centre.X)).ToList();
        return Split(sorted[..(sorted.Count / 2)]).Concat(Split(sorted[(sorted.Count / 2)..]));
    }

    private static bool Fits(IEnumerable<ModKey> plugins, int combinable) => combinable <= MostCombinable && WithFixed(plugins).Count <= Forms.Most;

    private static HashSet<ModKey> WithFixed(IEnumerable<ModKey> plugins) => [.. LoadOrder.Fixed, .. plugins];

    private static string? NoteOf(ModKey key, string path) => LoadOrder.Guarded(key, () =>
    {
        using var mod = Fallout4Mod.CreateFromBinaryOverlay(path, Fallout4Release.Fallout4);
        return mod.ModHeader.Description;
    });

    private sealed class Block(List<Unit> units)
    {
        public List<Unit> Units { get; } = [.. units];

        public HashSet<ModKey> Plugins { get; } = [.. units.SelectMany(u => u.Plugins)];

        public int Combinable { get; private set; } = units.Sum(u => u.Combinable);

        public void Add(Block other)
        {
            Units.AddRange(other.Units);
            Plugins.UnionWith(other.Plugins);
            Combinable += other.Combinable;
        }
    }
}
