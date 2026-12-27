// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using Mutagen.Bethesda;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Mutagen.Bethesda.Plugins.Cache;
using Mutagen.Bethesda.Plugins.Records;

namespace Pvb;

/// <summary>A cell with each plugin's version of it, the winner last.</summary>
public sealed class CellVersions(FormKey key, WorldspaceVersions? worldspace)
{
    public FormKey Key { get; } = key;

    /// <summary>Null for an interior.</summary>
    public WorldspaceVersions? Worldspace { get; } = worldspace;

    public List<(ModKey Plugin, ICellGetter Record)> Versions { get; } = [];

    public ICellGetter Winner => Versions[^1].Record;

    public (int X, int Y) Grid => Winner.Grid is { } g ? (g.Point.X, g.Point.Y) : throw new PvbException($"{Key}: an exterior cell without a grid");

    /// <summary>Whether its record lets it have a tome.</summary>
    public bool MayHaveTome => (Winner.MajorRecordFlagsRaw & (int)Cell.MajorFlag.NoPreVis) == 0;

    /// <summary>Whether any plugin gives it combined meshes or a tome.</summary>
    public bool HasFiles => Versions.Any(v => v.Record.PreCombinedFilesTimestamp is not null || v.Record.PreVisFilesTimestamp is not null || v.Record.CombinedMeshes is { Count: > 0 });

    public override string ToString() => Winner.EditorID is { } id ? $"{id} ({Key})" : Key.ToString();
}

/// <summary>A worldspace with each plugin's version of it, the winner last.</summary>
public sealed class WorldspaceVersions
{
    private readonly Lazy<Dictionary<(int X, int Y), CellVersions>> _cells;

    public WorldspaceVersions(FormKey key)
    {
        Key = key;
        _cells = new(ReadCells);
    }

    public FormKey Key { get; }

    public List<(ModKey Plugin, IWorldspaceGetter Record)> Versions { get; } = [];

    public IWorldspaceGetter Winner => Versions[^1].Record;

    /// <summary>Its cells by grid, but for the one its persistent references are in.</summary>
    public IReadOnlyDictionary<(int X, int Y), CellVersions> Cells => _cells.Value;

    private Dictionary<(int X, int Y), CellVersions> ReadCells()
    {
        var byKey = new Dictionary<FormKey, CellVersions>();
        foreach (var (plugin, world) in Versions)
        {
            foreach (var cell in world.SubCells.SelectMany(b => b.Items).SelectMany(s => s.Items).Where(c => c.Grid is not null))
            {
                if (!byKey.TryGetValue(cell.FormKey, out var versions))
                {
                    byKey[cell.FormKey] = versions = new CellVersions(cell.FormKey, this);
                }
                versions.Versions.Add((plugin, cell));
            }
        }
        var cells = new Dictionary<(int X, int Y), CellVersions>();
        foreach (var cell in byKey.Values)
        {
            cells[cell.Grid] = cell;
        }
        return cells;
    }
}

/// <summary>The cells and worldspaces of a load order.</summary>
public sealed class World
{
    public World(IReadOnlyList<IFallout4ModGetter> mods)
    {
        Mods = mods;
        Links = mods.ToImmutableLinkCache();
        foreach (var mod in mods)
        {
            var (cells, worlds) = LoadOrder.Guarded(mod.ModKey, () => (mod.Cells.SelectMany(b => b.SubBlocks).SelectMany(s => s.Cells).ToList(), mod.Worldspaces.ToList()));
            foreach (var cell in cells)
            {
                if (!Interiors.TryGetValue(cell.FormKey, out var versions))
                {
                    Interiors[cell.FormKey] = versions = new CellVersions(cell.FormKey, null);
                }
                versions.Versions.Add((mod.ModKey, cell));
            }
            foreach (var world in worlds)
            {
                if (!Worldspaces.TryGetValue(world.FormKey, out var versions))
                {
                    Worldspaces[world.FormKey] = versions = new WorldspaceVersions(world.FormKey);
                }
                versions.Versions.Add((mod.ModKey, world));
            }
        }
    }

    public IReadOnlyList<IFallout4ModGetter> Mods { get; }

    public ILinkCache<IFallout4Mod, IFallout4ModGetter> Links { get; }

    public Dictionary<FormKey, CellVersions> Interiors { get; } = [];

    public Dictionary<FormKey, WorldspaceVersions> Worldspaces { get; } = [];
}
