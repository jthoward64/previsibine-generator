// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using Mutagen.Bethesda;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Mutagen.Bethesda.Plugins.Records;

namespace Pvb;

/// <summary>The plugin that tells the game of the built files: an override of each built cell, without its references.</summary>
public sealed class Patch
{
    private readonly Fallout4Mod _mod;
    private readonly Dictionary<FormKey, ICell> _cells = [];

    public Patch(ModKey name, World world, IEnumerable<Choice> built)
    {
        _mod = new Fallout4Mod(name, Fallout4Release.Fallout4);
        foreach (var choice in built)
        {
            var copy = world.Links.ResolveContext<ICell, ICellGetter>(choice.Cell.Key).GetOrAddAsOverride(_mod);
            copy.Persistent.Clear();
            copy.Temporary.Clear();
            copy.NavigationMeshes.Clear();
            copy.Landscape = null;
            // made again, and large
            copy.PhysicsReferences = null;
            if (choice.Precombine)
            {
                copy.CombinedMeshes = null;
                copy.CombinedMeshReferences = null;
            }
            _cells[choice.Cell.Key] = copy;
        }
    }

    /// <summary>The plugins its records name.</summary>
    public IEnumerable<ModKey> Plugins =>
        _mod.EnumerateFormLinks().Select(l => l.FormKey).Concat(_mod.EnumerateMajorRecords().Select(r => r.FormKey)).Where(k => !k.IsNull).Select(k => k.ModKey);

    /// <summary>Puts what the library says of a cell in its record.</summary>
    /// <param name="stamp">The day the files were made, as version control has it.</param>
    public unsafe void Take(PvbCellOut* made, Forms forms, ushort stamp)
    {
        var cell = _cells[forms.Key(made->FormId)];
        cell.VersionControl = stamp;
        if (made->HasCombined != 0)
        {
            cell.PreCombinedFilesTimestamp = stamp;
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
            cell.PreVisFilesTimestamp = stamp;
            cell.PhysicsReferences = [];
            foreach (var id in new ReadOnlySpan<uint>(made->Physics, checked((int)made->PhysicsCount)))
            {
                cell.PhysicsReferences.Add(forms.Key(id).ToLink<IPlacedThingGetter>());
            }
        }
        else
        {
            // the tome it had is not of its new meshes
            cell.PreVisFilesTimestamp = null;
            cell.PhysicsReferences = null;
            cell.InPreVisFileOf.Clear();
        }
        if (made->HasTomeOf != 0)
        {
            cell.InPreVisFileOf.SetTo(forms.Key(made->InTomeOf));
        }
    }

    public void Write(string path, Forms forms)
    {
        _mod.IsMaster = _mod.ModKey.Type is ModType.Master;
        // overrides only, so it needs no full slot
        _mod.IsSmallMaster = true;
        // the tomes have form ids by this list, needed by a record or not
        _mod.BeginWrite.ToPath(path).WithNoLoadOrder().WithExplicitOverridingMasterList(forms.Masters).Write();
    }
}
