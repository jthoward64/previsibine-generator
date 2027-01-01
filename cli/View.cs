// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Globalization;
using Mutagen.Bethesda;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;

namespace Pvb;

/// <summary>Tells a viewer of a load order: what cells and files it has, then each cell that is asked for. docs/CLI.md has
/// the format.</summary>
public sealed class View(World world, Install install, IReadOnlyList<string> archives, IReadOnlyList<Listed> plugins, TextWriter to)
{
    private readonly Lazy<CellReader> _reader = new(() => new CellReader(world));
    private readonly Lazy<Regions> _regions = new(() => new Regions(world, install.Plugins));

    public void Run(TextReader from)
    {
        Index();
        while (from.ReadLine() is { } line)
        {
            try
            {
                Answer(line.Split('\t'));
                Line("done");
            }
            catch (PvbException e)
            {
                Line("error", e.Message.ReplaceLineEndings(" "));
            }
            to.Flush();
        }
    }

    private void Line(params IEnumerable<object?> fields) => to.WriteLine(string.Join('\t', fields.Select(f => f is float v ? v.ToString("R", CultureInfo.InvariantCulture) : f)));

    private void Index()
    {
        foreach (var folder in install.Folders)
        {
            Line("folder", folder);
        }
        foreach (var archive in archives)
        {
            Line("archive", archive);
        }
        foreach (var (plugin, active) in plugins)
        {
            Line(active ? "plugin" : "inactive", plugin);
        }
        foreach (var cell in world.Interiors.Values)
        {
            Line("interior", cell.Key, cell.Winner.EditorID, Previs(cell), Combined(cell));
        }
        foreach (var worldspace in world.Worldspaces.Values.Where(w => w.Cells.Count > 0))
        {
            Line("world", worldspace.Key, worldspace.Winner.EditorID);
            foreach (var cluster in worldspace.Cells.Values.GroupBy(c => Selection.CentreOf(c.Grid)).OrderBy(c => c.Key))
            {
                Line("cluster", $"{cluster.Key.X},{cluster.Key.Y}", cluster.Any(c => Previs(c) is not null) ? 1 : 0);
            }
        }
        Line("ready");
        to.Flush();
    }

    /// <summary>The plugin whose previs the game takes for a cell, or null.</summary>
    private static string? Previs(CellVersions cell) => cell.HasPrevis ? cell.Whole.Last().Plugin.ToString() : null;

    private static string? Combined(CellVersions cell) => cell.Winner.CombinedMeshes is { Count: > 0 } ? cell.Whole.Last().Plugin.ToString() : null;

    private void Answer(string[] asked)
    {
        FormKey Key(string text) => FormKey.TryFactory(text, out var key) ? key : throw new PvbException($"{text}: not a form key");
        switch (asked)
        {
            case ["interior", var id]:
                var cell = world.Interiors.GetValueOrDefault(Key(id)) ?? throw new PvbException($"no interior {id}");
                Dump([cell], cell);
                break;
            case ["cluster", var id, var x, var y] when int.TryParse(x, CultureInfo.InvariantCulture, out var cx) && int.TryParse(y, CultureInfo.InvariantCulture, out var cy):
                var worldspace = world.Worldspaces.GetValueOrDefault(Key(id)) ?? throw new PvbException($"no worldspace {id}");
                var centre = worldspace.Cells.GetValueOrDefault((cx, cy)) ?? throw new PvbException($"no cell at {x},{y}, which the game would find the cluster's previs by");
                // the centre first
                Dump(Selection.Around(worldspace, (cx, cy)).OrderBy(c => c != centre), centre);
                break;
            case ["reference", var id]:
                Find(world.KeyOf(id));
                break;
            default:
                throw new PvbException($"{string.Join(' ', asked)}: not understood");
        }
    }

    private void Find(FormKey key)
    {
        var (placed, cell, worldspace) = CellReader.Find(world, key) ?? throw new PvbException($"{key}: no plugin of the load order places a reference of that ID");
        if (placed.IsDeleted)
        {
            throw new PvbException($"{key}: deleted by the load order");
        }
        if (placed is not IPositionRotationGetter { Position: var at })
        {
            throw new PvbException($"{key}: has no position");
        }
        var link = CellReader.BaseOf(placed);
        var name = link is { IsNull: false } && world.Winners.TryResolve(link.FormKey, link.Type, out var made) ? made.EditorID : null;
        Line("reference", key, name ?? link?.FormKey.ToString(), at.X, at.Y, at.Z);
        if (worldspace is null)
        {
            Line("interior", cell.FormKey);
            return;
        }
        var own = worldspace.Cells.Values.FirstOrDefault(c => c.Key == cell.FormKey);
        var centre = Selection.CentreOf(own?.Grid ?? ((int)MathF.Floor(at.X / CellReader.CellSize), (int)MathF.Floor(at.Y / CellReader.CellSize)));
        Line("cluster", worldspace.Key, centre.X, centre.Y);
    }

    /// <param name="named">The cell whose plugin numbers the forms, as the tome's are.</param>
    private void Dump(IEnumerable<CellVersions> cells, CellVersions named)
    {
        var plugin = named.Whole.Last().Plugin;
        var masters = world.Mods.First(m => m.ModKey == plugin).ModHeader.MasterReferences.Select(m => m.Master);
        foreach (var cell in _reader.Value.Read(cells))
        {
            Line("cell", cell.Cell.Winner.EditorID);
            Dump(cell, plugin, masters);
        }
    }

    private void Dump(CellData data, ModKey plugin, IEnumerable<ModKey> masters)
    {
        static string At(Noggog.P3Float v) => string.Create(CultureInfo.InvariantCulture, $"{v.X:R} {v.Y:R} {v.Z:R}");
        static string Row<T>(IEnumerable<T> items) => string.Join(' ', items);
        var cell = data.Cell.Winner;
        Line("# cell", data.Cell.Key);
        Line("# plugin", plugin);
        Line("# masters", Row(masters));
        if (data.Cell.Worldspace is { } worldspace)
        {
            Line("# worldspace", worldspace.Key, worldspace.Winner.EditorID);
            Line("# worldspace flags", worldspace.Winner.Flags);
            Line("# worldspace default land height", data.DefaultLand);
            Line("# grid", $"{data.Cell.Grid.X},{data.Cell.Grid.Y}");
            if (Selection.CentreOf(data.Cell.Grid) == data.Cell.Grid)
            {
                // by which the game finds the previs it holds with this cluster's
                var (x, y) = data.Cell.Grid;
                var around = new[] { -3, 0, 3 }.SelectMany(i => new[] { -3, 0, 3 }, (i, j) => (x + i, y + j)).Where(at => at != (x, y));
                Line("# centres around", Row(around.Select(at => worldspace.Cells.GetValueOrDefault(at)).OfType<CellVersions>().Where(c => Previs(c) is not null).Select(c => c.Key)));
            }
        }
        if (_regions.Value.Of(data.Cell) is > Regions.Default and var threshold)
        {
            Line("# occlusion threshold", threshold);
        }
        Line("# XPRI physics references", data.Physics.Count, Row(data.Physics));
        Line("# XCRI combined meshes", data.Combined.Count, Row(data.Combined.Select(m => m.ToString("X8"))));
        if (data.Land is { } land)
        {
            Line("# land", land.Key, land.Offset, "33x33", Row(land.Deltas));
        }
        foreach (var m in data.Markers)
        {
            Line("# room", m.Key, m.Portal ? "portal" : "room", At(m.Position), At(m.Rotation), m.Scale, At(m.HalfExtents), m.Master ? "master" : "", Row(m.Linked));
        }
        var swaps = new Dictionary<string, int>();
        foreach (var swap in data.Refs.Where(r => r.Swap.Count > 0).Select(SwapOf).Distinct())
        {
            swaps[swap] = swaps.Count;
            Line("# swap", swaps[swap], swap);
        }
        var collections = new Dictionary<IReadOnlyList<PartData>, int>();
        foreach (var parts in data.Refs.Select(r => r.Base.Parts).Where(p => p.Count > 0).Distinct())
        {
            collections[parts] = collections.Count;
            foreach (var p in parts)
            {
                Line("# part", collections[parts], p.Model, Swaps(p.Swap), p.Remap, string.Join(';', p.Placements.Select(at => $"{At(at.Position)} {At(at.Rotation)} {at.Scale.ToString("R", CultureInfo.InvariantCulture)}")));
            }
        }
        var combined = (cell.CombinedMeshReferences ?? []).DistinctBy(r => r.Reference.FormKey).ToDictionary(r => r.Reference.FormKey, r => r.CombinedMesh);
        foreach (var r in data.Refs)
        {
            var type = r.Base.Kind switch { PvbKind.Static => "STAT", PvbKind.StaticCollection => "SCOL", PvbKind.Furniture => "FURN", PvbKind.Door => "DOOR", _ => "" };
            var bounds = r.Base.Bounds is { } b ? $"{b.First.X} {b.First.Y} {b.First.Z} {b.Second.X} {b.Second.Y} {b.Second.Z}" : "";
            Line(r.Key, null, null, null, r.Base.Link.FormKey, r.Base.EditorId, type, r.Base.Model, r.Position.X, r.Position.Y, r.Position.Z, r.Rotation.X, r.Rotation.Y, r.Rotation.Z, r.Scale, Row(Words(r)), null, bounds);
        }

        static string SwapOf(RefData r) => Swaps(r.Swap);

        static string Swaps(IReadOnlyList<(string From, string To, float? Remap)> swap) => string.Join(';', swap.Select(s => string.Create(CultureInfo.InvariantCulture, $"{s.From}={s.To}={s.Remap:R}")));

        IEnumerable<string> Words(RefData r)
        {
            if (combined.TryGetValue(r.Key, out var mesh))
            {
                yield return $"precombined={mesh:X8}";
            }
            if (r.Swap.Count > 0)
            {
                yield return $"swap={swaps[SwapOf(r)]}";
            }
            if (r.Base.Parts.Count > 0)
            {
                yield return $"parts={collections[r.Base.Parts]}";
            }
            if (r.Base.Remap is { } remap)
            {
                yield return string.Create(CultureInfo.InvariantCulture, $"remap={remap:R}");
            }
            if (r.AlphaCutoff is { } cutoff)
            {
                yield return $"alpha-cutoff={cutoff}";
            }
            if (r.Base.Leaf is { } leaf)
            {
                yield return string.Create(CultureInfo.InvariantCulture, $"leaf={leaf.Amplitude:R},{leaf.Frequency:R}");
            }
            foreach (var (fact, word) in new[]
            {
                (PvbFacts.EnableParent, "enable-parent=yes"), (PvbFacts.Attach, "attach"), (PvbFacts.Emittance, "emittance"),
                (PvbFacts.LocationRefType, "loc-ref-type"), (PvbFacts.Scripted, "scripted"), (PvbFacts.Workshop, "workshop"),
            })
            {
                if (r.Facts.HasFlag(fact))
                {
                    yield return word;
                }
            }
            foreach (var keyword in r.Linked)
            {
                yield return $"linked={(keyword.IsNull ? "none" : keyword)}";
            }
            if (r.Base.Kind == PvbKind.Door)
            {
                yield return $"load-door={(r.Facts.HasFlag(PvbFacts.LoadDoor) ? "yes" : "no")}";
            }
            if (!r.Room.IsNull)
            {
                yield return $"room={r.Room}";
            }
            yield return $"base-flags=0x{r.Base.Flags:X8}";
            yield return $"0x{r.RefFlags:X8}";
        }
    }
}
