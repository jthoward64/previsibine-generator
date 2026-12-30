// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Globalization;
using Mutagen.Bethesda;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Mutagen.Bethesda.Plugins.Records;

namespace Pvb;

/// <summary>The groups a plugin has a cell in: by grid, or of an interior by number, which is X.</summary>
public readonly record struct Block((int X, int Y) Outer, (int X, int Y) Inner);

/// <summary>A cell with each plugin's version of it, in load order.</summary>
public sealed class CellVersions(FormKey key, WorldspaceVersions? worldspace)
{
    public FormKey Key { get; } = key;

    /// <summary>Null for an interior.</summary>
    public WorldspaceVersions? Worldspace { get; } = worldspace;

    public List<(ModKey Plugin, ICellGetter Record, Block Block)> Versions { get; } = [];

    /// <summary>The versions whose own fields the game reads: of a partial one it takes the references alone.</summary>
    public IEnumerable<(ModKey Plugin, ICellGetter Record, Block Block)> Whole => Versions.Where(v => !World.IsPartial(v.Record)).DefaultIfEmpty(Versions[^1]);

    /// <summary>The last of <see cref="Whole"/>.</summary>
    public ICellGetter Winner => Whole.Last().Record;

    public (int X, int Y) Grid => Winner.Grid is { } g ? (g.Point.X, g.Point.Y) : throw new PvbException($"{Key}: an exterior cell without a grid");

    /// <summary>Whether its record lets it have a tome.</summary>
    public bool MayHaveTome => (Winner.MajorRecordFlagsRaw & (int)Cell.MajorFlag.NoPreVis) == 0;

    public bool HasPrevis => MayHaveTome && Winner.PreVisFilesTimestamp is not null;

    /// <summary>Whether any plugin gives it combined meshes or a tome.</summary>
    public bool HasFiles => Whole.Any(v => v.Record.PreCombinedFilesTimestamp is not null || v.Record.PreVisFilesTimestamp is not null || v.Record.CombinedMeshes is { Count: > 0 });

    public override string ToString() => Winner.EditorID is { } id ? $"{id} ({Key})" : Key.ToString();
}

/// <summary>A worldspace with each plugin's version of it, in load order.</summary>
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

    public IWorldspaceGetter Winner => Versions.Select(v => v.Record).Where(r => !World.IsPartial(r)).LastOrDefault(Versions[^1].Record);

    /// <summary>Its cells by grid, but for the one its persistent references are in.</summary>
    public IReadOnlyDictionary<(int X, int Y), CellVersions> Cells => _cells.Value;

    private Dictionary<(int X, int Y), CellVersions> ReadCells()
    {
        var byKey = new Dictionary<FormKey, CellVersions>();
        var read = Each.Of(Versions, v => v.Record.SubCells.SelectMany(b => b.Items.SelectMany(s => s.Items.Select(c => (Cell: c, Block: new Block((b.BlockNumberX, b.BlockNumberY), (s.BlockNumberX, s.BlockNumberY))))))
            .Where(c => c.Cell.Grid is not null || World.IsPartial(c.Cell)).ToList());
        foreach (var ((plugin, _), version) in Versions.Zip(read))
        {
            foreach (var (cell, block) in version)
            {
                if (!byKey.TryGetValue(cell.FormKey, out var versions))
                {
                    byKey[cell.FormKey] = versions = new CellVersions(cell.FormKey, this);
                }
                versions.Versions.Add((plugin, cell, block));
            }
        }
        var cells = new Dictionary<(int X, int Y), CellVersions>();
        foreach (var cell in byKey.Values.Where(c => c.Winner.Grid is not null))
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
        Winners = new Winners(mods);
        var read = Each.Of(mods, mod => LoadOrder.Guarded(mod.ModKey, () => (mod.Cells.SelectMany(b => b.SubBlocks.SelectMany(s => s.Cells.Select(c => (Cell: c, Block: new Block((b.BlockNumber, 0), (s.BlockNumber, 0)))))).ToList(), mod.Worldspaces.ToList())));
        foreach (var (mod, (cells, worlds)) in mods.Zip(read))
        {
            if (LoadOrder.IsMaster(mod))
            {
                Masters.Add(mod.ModKey);
            }
            if (LoadOrder.IsLight(mod))
            {
                Light.Add(mod.ModKey);
            }
            foreach (var (cell, block) in cells)
            {
                if (!Interiors.TryGetValue(cell.FormKey, out var versions))
                {
                    Interiors[cell.FormKey] = versions = new CellVersions(cell.FormKey, null);
                }
                versions.Versions.Add((mod.ModKey, cell, block));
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

    public Winners Winners { get; }

    /// <summary>The plugins loaded as masters.</summary>
    public HashSet<ModKey> Masters { get; } = [];

    /// <summary>The plugins without a slot of their own.</summary>
    public HashSet<ModKey> Light { get; } = [];

    public Dictionary<FormKey, CellVersions> Interiors { get; } = [];

    public Dictionary<FormKey, WorldspaceVersions> Worldspaces { get; } = [];

    /// <summary>The form of <c>XXXXXX:Plugin.esm</c>, or of an id as the running game has it.</summary>
    public FormKey KeyOf(string text)
    {
        text = text.Trim();
        if (FormKey.TryFactory(text, out var key))
        {
            return key;
        }
        var hex = text.StartsWith("0x", StringComparison.OrdinalIgnoreCase) ? text[2..] : text;
        if (hex.Length > 8 || !uint.TryParse(hex, NumberStyles.AllowHexSpecifier, CultureInfo.InvariantCulture, out var id))
        {
            throw new PvbException($"{text}: not a form ID such as 0001BAE5, or 01BAE5:Fallout4.esm");
        }
        var light = id >> 24 == 0xFE;
        var place = light ? id >> 12 & 0xFFF : id >> 24;
        var plugin = Mods.Select(m => m.ModKey).Where(m => Light.Contains(m) == light).Skip((int)place).FirstOrDefault(ModKey.Null);
        return plugin.IsNull ? throw new PvbException($"{text}: no plugin has that place in the load order") : new(plugin, id & (light ? 0xFFFu : 0xFF_FFFF));
    }

    /// <summary>Whether the game skips the fields of this version of a cell or worldspace.</summary>
    public static bool IsPartial(IMajorRecordGetter record) => (record.MajorRecordFlagsRaw & (int)Cell.MajorFlag.PartialForm) != 0;

    /// <summary>Whether the game finds files of the cell: it names them with the light slot of the cell's plugin, which is
    /// not fixed.</summary>
    public bool CanNameFiles(CellVersions cell) => !Light.Contains(cell.Key.ModKey);
}
