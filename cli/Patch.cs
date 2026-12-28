// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using Mutagen.Bethesda;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Mutagen.Bethesda.Plugins.Records;

namespace Pvb;

/// <summary>The plugin that tells the game of the built files: an override of each built cell, with only those of its references
/// that would make the game drop its combined meshes.</summary>
public sealed class Patch
{
    private readonly Fallout4Mod _mod;
    private readonly ushort _stamp;
    private readonly Places? _places;
    private readonly Dictionary<FormKey, ICell> _cells = [];
    private readonly Dictionary<FormKey, HashSet<ModKey>> _worldspaces = [];
    private readonly HashSet<FormKey> _culled = [];
    private readonly Dictionary<FormKey, List<IPlaced>> _late = [];

    /// <param name="note">For its header, or null.</param>
    /// <param name="stamp">The day the files are made, as version control has it.</param>
    /// <param name="places">What the ids in XPRI are by, or null for the patch's masters.</param>
    public Patch(ModKey name, string? note, World world, IEnumerable<Choice> built, ushort stamp, Places? places)
    {
        _mod = new Fallout4Mod(name, Fallout4Release.Fallout4);
        _mod.ModHeader.Description = note;
        _stamp = stamp;
        _places = places;
        var edits = new KeptEdits(world);
        foreach (var choice in built)
        {
            var winner = choice.Cell.Whole.Last();
            if (choice.Cell.Worldspace is { } worldspace && !_mod.Worldspaces.ContainsKey(worldspace.Key))
            {
                var record = worldspace.Winner.DeepCopy(new Worldspace.TranslationMask(true) { TopCell = false, SubCells = false });
                _mod.Worldspaces.Add(record);
                // later its cells are in it
                _worldspaces[worldspace.Key] = Named(record).ToHashSet();
            }
            var copy = world.Links.ResolveAllContexts<ICell, ICellGetter>(choice.Cell.Key).First(c => c.ModKey == winner.Plugin).GetOrAddAsOverride(_mod);
            copy.Persistent.Clear();
            copy.Temporary.Clear();
            copy.NavigationMeshes.Clear();
            copy.Landscape = null;
            // made again, and large
            copy.PhysicsReferences = null;
            copy.IsCompressed &= places is null;
            if (choice.Precombine)
            {
                copy.CombinedMeshes = null;
                copy.CombinedMeshReferences = null;
            }
            Kept.AddRange(edits.Restore(choice.Cell, (Cell)copy));
            _cells[choice.Cell.Key] = copy;
            if (choice.Cell.Whole.Any(v => v.Record.PhysicsReferences is { Count: > 0 }))
            {
                _culled.Add(choice.Cell.Key);
            }
            var date = choice.Precombine ? stamp : winner.Record.PreCombinedFilesTimestamp ?? 0;
            if (choice.Cell.Worldspace is null && date != 0)
            {
                _late[choice.Cell.Key] = Late(world, choice.Cell, date);
            }
        }
    }

    /// <summary>The edits of the built cells that a later plugin had lost.</summary>
    public List<KeptEdit> Kept { get; } = [];

    /// <summary>The plugins that the record of a cell it has names, those of its references and that of its worldspace.</summary>
    public IEnumerable<ModKey> PluginsOf(CellVersions cell) =>
        Named(_cells[cell.Key]).Concat(_late.GetValueOrDefault(cell.Key, []).SelectMany(Named)).Concat(cell.Worldspace is { } w ? _worldspaces[w.Key] : []);

    /// <summary>Puts what the library says of a cell in its record.</summary>
    public unsafe void Take(PvbCellOut* made, Forms forms)
    {
        var cell = _cells[forms.Key(made->FormId)];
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
            if (made->PhysicsCount == 0 && _culled.Contains(cell.FormKey))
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
        if (_late.Remove(cell.FormKey, out var late) && cell.CombinedMeshReferences is { } combined)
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
        foreach (var (plugin, version) in cell.Versions)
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

    private static IEnumerable<ModKey> Named(IMajorRecordGetter record) => record.EnumerateFormLinks().Select(l => l.FormKey).Append(record.FormKey).Where(k => !k.IsNull).Select(k => k.ModKey);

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
