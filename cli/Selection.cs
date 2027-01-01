// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using Mutagen.Bethesda.Plugins;

namespace Pvb;

/// <summary>A cell the library is given: to build its combined meshes or its tome again, or neither, only to read it.</summary>
public sealed record Choice(CellVersions Cell, bool Precombine, bool Previs)
{
    public bool Built => Precombine || Previs;
}

/// <summary>What to build, and the cells only read for it.</summary>
public sealed class Selection
{
    /// <summary>Cells from its centre that the library reads for an exterior cluster: the cluster and the ring around it.</summary>
    private const int Reach = 2;

    private readonly World _world;
    private readonly bool _precombine;
    private readonly bool _previs;

    /// <summary>Whether cells without combined meshes or previs are built as well.</summary>
    private readonly bool _new;

    private Selection(World world, Arguments arguments) => (_world, _precombine, _previs, _new) = (world, !arguments.NoPrecombine, !arguments.NoPrevis, arguments.New);

    public List<CellVersions> Interiors { get; } = [];

    public List<(WorldspaceVersions World, (int X, int Y) Centre)> Clusters { get; } = [];

    /// <summary>Those of <see cref="Clusters"/> that keep their combined meshes.</summary>
    private readonly HashSet<(WorldspaceVersions World, (int X, int Y) Centre)> _around = [];

    /// <summary>What was asked for and is not built.</summary>
    public List<string> LeftOut { get; } = [];

    /// <param name="broken">The cells to choose among, or null for all.</param>
    public static Selection Of(World world, Arguments arguments, IReadOnlySet<FormKey>? broken)
    {
        if (arguments.OnlyPlugins.Except(world.Mods.Select(m => m.ModKey)).ToList() is { Count: > 0 } absent)
        {
            throw new PvbException($"--only-plugin: not in the load order: {string.Join(", ", absent)}");
        }
        var selection = new Selection(world, arguments);
        var named = arguments.Cells.ToDictionary(c => c, _ => false, StringComparer.OrdinalIgnoreCase);
        bool Named(CellVersions cell)
        {
            var names = named.Keys.Where(n => Is(n, cell.Key, cell.Winner.EditorID)).ToList();
            names.ForEach(n => named[n] = true);
            return names.Count > 0;
        }
        bool FromPlugin(CellVersions cell) => broken?.Contains(cell.Key) != false && (arguments.OnlyPlugins.Count == 0 || cell.Versions.Any(v => arguments.OnlyPlugins.Contains(v.Plugin)));

        // a worldspace or cluster is a filter on exteriors, so neither leaves interiors in
        if (!arguments.OnlyExteriors && arguments.Worldspaces.Count == 0 && arguments.Clusters.Count == 0)
        {
            var without = 0;
            foreach (var cell in world.Interiors.Values.Where(FromPlugin))
            {
                if (named.Count > 0 ? !Named(cell) : !(cell.HasFiles || selection._new))
                {
                    without += named.Count == 0 ? 1 : 0;
                    continue;
                }
                if (selection.Choose(cell).Built)
                {
                    selection.Interiors.Add(cell);
                    if (selection._previs && !cell.Winner.IsDeleted && !cell.MayHaveTome)
                    {
                        selection.LeftOut.Add($"previs of {cell}: marked No Previs");
                    }
                }
                else
                {
                    selection.LeftOut.Add(world.CanNameFiles(cell) ? $"{cell}: deleted, or marked No Previs and its meshes are kept" : $"{cell}: of a light plugin, whose cells the game finds no files for");
                }
            }
            if (without > 0)
            {
                selection.LeftOut.Add($"{without} interiors: {NothingYet}");
            }
        }
        if (!arguments.OnlyInteriors)
        {
            foreach (var name in arguments.Worldspaces.Where(n => !world.Worldspaces.Values.Any(w => Is(n, w.Key, w.Winner.EditorID))))
            {
                throw new PvbException($"no worldspace {name}");
            }
            foreach (var worldspace in world.Worldspaces.Values.Where(w => arguments.Worldspaces.Count == 0 || arguments.Worldspaces.Any(n => Is(n, w.Key, w.Winner.EditorID))))
            {
                selection.AddClusters(worldspace, arguments, FromPlugin, named.Count > 0 ? Named : null);
            }
        }
        if (named.FirstOrDefault(n => !n.Value).Key is { } unknown)
        {
            throw new PvbException($"no cell {unknown} among those the other filters leave");
        }
        var nextDoor = selection.NextDoor();
        if (arguments.Around)
        {
            selection._around.UnionWith(nextDoor);
            selection.Clusters.AddRange(nextDoor);
        }
        else if (nextDoor.Count > 0 && !arguments.Check)
        {
            var remedy = arguments.NoPrevis ? "" : "; --around builds it too";
            selection.LeftOut.Add($"previs of {nextDoor.Count} clusters next to those built, from which new combined meshes can be hidden{remedy}: {string.Join(", ", nextDoor.Select(Name))}");
        }
        return selection;
    }

    /// <param name="Combined">Cells whose combined meshes are built.</param>
    public sealed record Counts(int Interiors, int Clusters, int Combined, int Tomes);

    public Counts Count() => new(Interiors.Count, Clusters.Count, Cells().Count(c => c.Precombine),
        Interiors.Count(c => Choose(c).Previs) + Clusters.Count(c => Cells(c.World, c.Centre).Any(n => n.Previs)));

    /// <summary>Every cell that is built or read.</summary>
    public IEnumerable<Choice> Cells() => Cells(Interiors, Clusters);

    /// <summary>The cells the library is given for some of <see cref="Interiors"/> and <see cref="Clusters"/>.</summary>
    public IEnumerable<Choice> Cells(IEnumerable<CellVersions> interiors, IEnumerable<(WorldspaceVersions World, (int X, int Y) Centre)> clusters)
    {
        foreach (var cell in interiors)
        {
            yield return Choose(cell);
        }
        foreach (var world in clusters.GroupBy(c => c.World, c => c.Centre))
        {
            var centres = world.ToHashSet();
            foreach (var (grid, cell) in world.Key.Cells.OrderBy(c => (c.Key.Y, c.Key.X)))
            {
                if (centres.Contains(CentreOf(grid)))
                {
                    yield return Choose(cell);
                }
                else if (Around(grid).Any(centres.Contains))
                {
                    yield return new Choice(cell, false, false);
                }
            }
        }
    }

    /// <summary>Those for one cluster alone.</summary>
    public IEnumerable<Choice> Cells(WorldspaceVersions world, (int X, int Y) centre) =>
        Around(world, centre).Select(c => CentreOf(c.Grid) == centre ? Choose(c) : new Choice(c, false, false));

    public Choice Choose(CellVersions cell) => new(cell, _precombine && !KeepsMeshes(cell) && !cell.Winner.IsDeleted && _world.CanNameFiles(cell), _previs && !cell.Winner.IsDeleted && cell.MayHaveTome && CanNameTome(cell));

    private bool KeepsMeshes(CellVersions cell) => cell.Worldspace is { } world && _around.Contains((world, CentreOf(cell.Grid)));

    /// <summary>A cluster's tome is named for its centre cell, which not every cluster has.</summary>
    private bool CanNameTome(CellVersions cell) =>
        cell.Worldspace is not { } world ? _world.CanNameFiles(cell) : world.Cells.TryGetValue(CentreOf(cell.Grid), out var centre) && _world.CanNameFiles(centre);

    /// <summary>The centre of the 3 x 3 cluster a cell is in.</summary>
    public static (int X, int Y) CentreOf((int X, int Y) grid)
    {
        static int Centre(int v) => (int)Math.Floor((v + 1) / 3.0) * 3;
        return (Centre(grid.X), Centre(grid.Y));
    }

    /// <summary>The cells the library reads for a cluster.</summary>
    public static IEnumerable<CellVersions> Around(WorldspaceVersions world, (int X, int Y) centre) => Around(centre).Where(world.Cells.ContainsKey).Select(g => world.Cells[g]);

    private static IEnumerable<(int X, int Y)> Around((int X, int Y) grid, int reach = Reach) =>
        from x in Enumerable.Range(grid.X - reach, 2 * reach + 1)
        from y in Enumerable.Range(grid.Y - reach, 2 * reach + 1)
        select (x, y);

    /// <summary>Clusters whose tomes stay but list combined meshes that are built again.</summary>
    private List<(WorldspaceVersions World, (int X, int Y) Centre)> NextDoor()
    {
        var chosen = Clusters.ToHashSet();
        bool Changes(CellVersions cell) => chosen.Contains((cell.Worldspace!, CentreOf(cell.Grid))) && Choose(cell).Precombine;
        bool Shows(CellVersions cell) => !cell.Winner.IsDeleted && cell.HasPrevis && CanNameTome(cell);
        return Clusters.SelectMany(c => Around(c.Centre, Reach + 1).Where(c.World.Cells.ContainsKey).Select(g => (c.World, Centre: CentreOf(g)))).Distinct()
            .Where(n => !chosen.Contains(n) && Around(n.World, n.Centre).ToList() is var read && read.Any(Changes) && read.Any(c => CentreOf(c.Grid) == n.Centre && Shows(c)))
            .OrderBy(n => n.World.Key.ToString()).ThenBy(n => n.Centre).ToList();
    }

    private static string Name((WorldspaceVersions World, (int X, int Y) Centre) cluster) => $"{cluster.World.Winner.EditorID} {cluster.Centre.X},{cluster.Centre.Y}";

    private static bool Is(string name, FormKey key, string? editorId) =>
        name.Equals(editorId, StringComparison.OrdinalIgnoreCase) || (FormKey.TryFactory(name, out var asked) && asked == key);

    private const string NothingYet = "no combined meshes or previs yet, which --new builds";

    private void AddClusters(WorldspaceVersions world, Arguments arguments, Func<CellVersions, bool> fromPlugin, Func<CellVersions, bool>? named)
    {
        var asked = arguments.Clusters.Select(CentreOf).ToHashSet();
        var without = 0;
        foreach (var cluster in world.Cells.Values.GroupBy(c => CentreOf(c.Grid)).OrderBy(c => c.Key))
        {
            var chosen = cluster.Where(c => fromPlugin(c) && (named is null || named(c))).ToList();
            if (chosen.Count == 0 || (asked.Count > 0 && !asked.Contains(cluster.Key)))
            {
                continue;
            }
            // one asked for by name, or of a worldspace asked for, is built whether or not it has any
            if (named is null && asked.Count == 0 && arguments.Worldspaces.Count == 0 && !_new && !chosen.Any(c => c.HasFiles))
            {
                without++;
                continue;
            }
            var name = Name((world, cluster.Key));
            if (_previs && !CanNameTome(chosen[0]))
            {
                LeftOut.Add($"previs of {name}: no centre cell the game would find it by");
            }
            if (cluster.Any(c => Choose(c).Built))
            {
                Clusters.Add((world, cluster.Key));
            }
            else
            {
                LeftOut.Add($"{name}: nothing its cells may have built again");
            }
        }
        if (without > 0)
        {
            LeftOut.Add($"{without} clusters of {world.Winner.EditorID}: {NothingYet}");
        }
    }
}
