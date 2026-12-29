// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using Mutagen.Bethesda;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Mutagen.Bethesda.Plugins.Records;
using Noggog;

namespace Pvb;

/// <summary>The record of a built cell as a patch starts from it.</summary>
/// <param name="Culled">Whether a plugin lists references in its XPRI.</param>
/// <param name="Late">Copies of the references of an interior that would make the game drop its combined meshes.</param>
/// <param name="Kept">The edits that a later plugin had lost.</param>
public sealed record CellCopy(CellVersions Of, Cell Record, bool Culled, IReadOnlyList<IPlaced> Late, IReadOnlyList<KeptEdit> Kept)
{
    /// <summary>The plugins that the record names, and those of its references.</summary>
    public IEnumerable<ModKey> Plugins => Patch.Named(Record).Concat(Late.SelectMany(Patch.Named));
}

/// <summary>The plugin that tells the game of the built files: an override of each built cell, with only those of its references
/// that would make the game drop its combined meshes.</summary>
public sealed class Patch
{
    private readonly Fallout4Mod _mod;
    private readonly ushort _stamp;
    private readonly Places? _places;
    // not the versions, which hold on to the load order
    private readonly Dictionary<FormKey, (Cell Record, bool Culled, IReadOnlyList<IPlaced> Late)> _cells = [];

    /// <param name="note">For its header, or null.</param>
    /// <param name="stamp">The day the files are made, as version control has it.</param>
    /// <param name="places">What the ids in XPRI are by, or null for the patch's masters.</param>
    /// <param name="cells">Those built, which it changes.</param>
    public Patch(ModKey name, string? note, IEnumerable<CellCopy> cells, ushort stamp, Places? places)
    {
        _mod = new Fallout4Mod(name, Fallout4Release.Fallout4);
        _mod.ModHeader.Description = note;
        _stamp = stamp;
        _places = places;
        foreach (var cell in cells)
        {
            CellsAt(cell.Of).Add(cell.Record);
            _cells[cell.Of.Key] = (cell.Record, cell.Culled, cell.Late);
        }
    }

    /// <summary>The records of cells to build, as <paramref name="stamp"/> dates their combined meshes.</summary>
    /// <param name="compressed">Whether they may be.</param>
    public static List<CellCopy> Copy(World world, IEnumerable<Choice> built, ushort stamp, bool compressed)
    {
        var edits = new KeptEdits(world);
        return Each.Of(built, choice =>
        {
            var winner = choice.Cell.Winner;
            var copy = winner.DeepCopy(new Cell.TranslationMask(true)
            {
                Persistent = false,
                Temporary = false,
                NavigationMeshes = false,
                Landscape = false,
                // made again, and large
                PhysicsReferences = false,
                CombinedMeshes = !choice.Precombine,
                CombinedMeshReferences = !choice.Precombine,
            });
            copy.IsCompressed &= compressed;
            var kept = edits.Restore(choice.Cell, copy).ToList();
            var date = choice.Precombine ? stamp : winner.PreCombinedFilesTimestamp ?? 0;
            return new CellCopy(choice.Cell, copy, choice.Cell.Whole.Any(v => v.Record.PhysicsReferences is { Count: > 0 }), choice.Cell.Worldspace is null && date != 0 ? Late(world, choice.Cell, date) : [], kept);
        });
    }

    /// <summary>The record of a worldspace without its cells.</summary>
    public static Worldspace Copy(WorldspaceVersions worldspace) => worldspace.Winner.DeepCopy(new Worldspace.TranslationMask(true) { TopCell = false, SubCells = false });

    /// <summary>The group a cell goes in, which is where the plugin its record is from has it.</summary>
    private ExtendedList<Cell> CellsAt(CellVersions cell)
    {
        var (outer, inner) = cell.Whole.Last().Block;
        if (cell.Worldspace is not { } of)
        {
            if (_mod.Cells.FirstOrDefault(b => b.BlockNumber == outer.X) is not { } block)
            {
                _mod.Cells.Add(block = new CellBlock { BlockNumber = outer.X, GroupType = GroupTypeEnum.InteriorCellBlock });
            }
            if (block.SubBlocks.Find(b => b.BlockNumber == inner.X) is not { } sub)
            {
                block.SubBlocks.Add(sub = new CellSubBlock { BlockNumber = inner.X, GroupType = GroupTypeEnum.InteriorCellSubBlock });
            }
            return sub.Cells;
        }
        if (!_mod.Worldspaces.TryGetValue(of.Key, out var world))
        {
            _mod.Worldspaces.Add(world = Copy(of));
        }
        if (world.SubCells.Find(b => (b.BlockNumberX, b.BlockNumberY) == outer) is not { } large)
        {
            world.SubCells.Add(large = new WorldspaceBlock { BlockNumberX = (short)outer.X, BlockNumberY = (short)outer.Y, GroupType = GroupTypeEnum.ExteriorCellBlock });
        }
        if (large.Items.Find(b => (b.BlockNumberX, b.BlockNumberY) == inner) is not { } small)
        {
            large.Items.Add(small = new WorldspaceSubBlock { BlockNumberX = (short)inner.X, BlockNumberY = (short)inner.Y, GroupType = GroupTypeEnum.ExteriorCellSubBlock });
        }
        return small.Items;
    }

    /// <summary>Puts what the library says of a cell in its record.</summary>
    public unsafe void Take(PvbCellOut* made, Forms forms)
    {
        var (cell, culled, late) = _cells[forms.Key(made->FormId)];
        cell.VersionControl = _stamp;
        if (made->HasCombined != 0)
        {
            cell.PreCombinedFilesTimestamp = _stamp;
            cell.CombinedMeshes = [];
            cell.CombinedMeshReferences = [];
            foreach (var mesh in new ReadOnlySpan<PvbMesh>(made->Meshes, checked((int)made->MeshCount)))
            {
                cell.CombinedMeshes.Add(mesh.Key);
                foreach (var id in new ReadOnlySpan<uint>(mesh.Refs, checked((int)mesh.RefCount)))
                {
                    cell.CombinedMeshReferences.Add(new CellCombinedMeshReference { Reference = forms.Key(id).ToLink<IPlacedThingGetter>(), CombinedMesh = mesh.Key });
                }
            }
        }
        if (made->HasPhysics != 0)
        {
            cell.PreVisFilesTimestamp = _stamp;
            cell.PhysicsReferences = [];
            foreach (var id in new ReadOnlySpan<uint>(made->Physics, checked((int)made->PhysicsCount)))
            {
                cell.PhysicsReferences.Add(forms.Key(id).ToLink<IPlacedThingGetter>());
            }
            // the game keeps the list of an earlier plugin when this one is empty
            if (made->PhysicsCount == 0 && culled)
            {
                cell.PhysicsReferences.Add(FormKey.Null.ToLink<IPlacedThingGetter>());
            }
        }
        else
        {
            // the tome it had is not of its new meshes
            cell.PreVisFilesTimestamp = null;
            cell.PhysicsReferences = null;
            cell.InPreVisFileOf.Clear();
            // without the flag the game loads a tome by the cell's name
            cell.MajorRecordFlagsRaw |= (int)Cell.MajorFlag.NoPreVis;
        }
        if (made->HasTomeOf != 0)
        {
            cell.InPreVisFileOf.SetTo(forms.Key(made->InTomeOf));
        }
        if (late.Count > 0 && cell.CombinedMeshReferences is { } combined)
        {
            var held = combined.Select(r => r.Reference.FormKey).ToHashSet();
            cell.Temporary.AddRange(late.Where(r => held.Contains(r.FormKey)));
        }
    }

    /// <summary>Copies, dated <paramref name="date"/>, of the references of an interior that would make the game drop its combined
    /// meshes: undated or later, and read when the cell loads, as those of masters are.</summary>
    private static List<IPlaced> Late(World world, CellVersions cell, ushort date)
    {
        var last = new Dictionary<FormKey, (ModKey Plugin, IPlacedGetter Record)>();
        foreach (var (plugin, version, _) in cell.Versions)
        {
            foreach (var placed in version.Persistent.Concat(version.Temporary))
            {
                last[placed.FormKey] = (plugin, placed);
            }
        }
        var late = new List<IPlaced>();
        foreach (var (plugin, record) in last.Values.Where(l => l.Record.FormKey.ModKey == cell.Key.ModKey && l.Record is IPlacedObjectGetter && !l.Record.IsDeleted))
        {
            if (world.Masters.Contains(plugin) && Dates.IsLate(record, date))
            {
                var copy = ((IPlacedObjectGetter)record).DeepCopy();
                copy.VersionControl = date;
                late.Add(copy);
            }
        }
        return late;
    }

    /// <summary>The plugins whose forms a record names, and its own.</summary>
    public static IEnumerable<ModKey> Named(IMajorRecordGetter record) => record.EnumerateFormLinks().Select(l => l.FormKey).Append(record.FormKey).Where(k => !k.IsNull).Select(k => k.ModKey);

    public void Write(string path, Forms forms)
    {
        _mod.IsMaster = _mod.ModKey.Type is ModType.Master;
        // the game reads no other override of a temporary reference that a master makes
        if (_mod.IsMaster && _mod.EnumerateMajorRecords<IPlacedGetter>().Select(r => r.ToLinkGetter<IFallout4MajorRecordGetter>()).ToList() is { Count: > 0 } placed)
        {
            _mod.ModHeader.OverriddenForms = [.. placed];
        }
        // overrides only, so it needs no full slot
        _mod.IsSmallMaster = true;
        // the tomes have form ids by this list, needed by a record or not
        _mod.BeginWrite.ToPath(path).WithNoLoadOrder().WithExplicitOverridingMasterList(forms.Masters).Write();
        if (_places is not null)
        {
            var bytes = File.ReadAllBytes(path);
            _places.Put(bytes, forms.Masters);
            File.WriteAllBytes(path, bytes);
        }
    }
}
