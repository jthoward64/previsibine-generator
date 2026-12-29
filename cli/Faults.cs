// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Mutagen.Bethesda.Plugins.Aspects;
using Mutagen.Bethesda.Plugins.Records;

namespace Pvb;

/// <summary>A reason why a cell's combined meshes or tome do not work in a load order, with the plugin that is it.</summary>
public sealed record Fault(ModKey Plugin, string What);

/// <summary>Finds cells whose combined meshes the game drops, does not find or shows as they no longer are.</summary>
public sealed class Faults(World world, AssetFiles files)
{
    private const int InitiallyDisabled = 0x800;

    public List<Fault> Of(CellVersions cell)
    {
        var faults = new List<Fault>();
        var last = LastOf(cell);
        var land = cell.Versions.FindLastIndex(v => v.Record.Landscape is not null);
        var (owner, date) = (-1, (ushort)0);
        var combined = new HashSet<FormKey>();
        Fault? dropped = null;
        for (var i = 0; i < cell.Versions.Count; i++)
        {
            var (plugin, record, _) = cell.Versions[i];
            if (!World.IsPartial(record))
            {
                // blank dates replace those of earlier plugins, blank lists do not
                date = record.PreCombinedFilesTimestamp ?? 0;
                if (record.CombinedMeshes is { } meshes)
                {
                    (owner, dropped) = (meshes.Count > 0 ? i : -1, null);
                    combined = record.CombinedMeshReferences?.Select(r => r.Reference.FormKey).ToHashSet() ?? [];
                }
            }
            // an exterior is read again plugin by plugin as it loads, with the references of masters. Of an interior the
            // references of other plugins are read at the start
            if (owner >= 0 && date != 0 && world.Masters.Contains(plugin) == cell.Worldspace is not null)
            {
                var read = record.Persistent.Concat(record.Temporary).Where(r => cell.Worldspace is null || last[r.FormKey].At == i);
                dropped ??= Late(cell, plugin, read, combined, date) ?? (i == land ? LateLand(record, plugin, date) : null);
            }
        }
        if (owner < 0)
        {
            return faults;
        }
        var whole = cell.Whole.Last();
        if (date == 0 && !world.Masters.Contains(cell.Versions[^1].Plugin))
        {
            dropped ??= new Fault(whole.Plugin, "overrides the cell without a date for its combined meshes");
        }
        if (cell.Worldspace is null && date != 0)
        {
            dropped ??= last.Values.Where(l => world.Masters.Contains(cell.Versions[l.At].Plugin)).GroupBy(l => cell.Versions[l.At].Plugin)
                .Select(g => Late(cell, g.Key, g.Select(l => l.Record), combined, date)).FirstOrDefault(f => f is not null);
        }
        if (dropped is not null)
        {
            faults.Add(dropped);
        }
        faults.AddRange(Changed(cell, last, owner, combined));
        faults.AddRange(Missing(cell, owner, whole.Record));
        return faults;
    }

    private static Dictionary<FormKey, (int At, IPlacedGetter Record)> LastOf(CellVersions cell)
    {
        var last = new Dictionary<FormKey, (int, IPlacedGetter)>();
        for (var i = 0; i < cell.Versions.Count; i++)
        {
            foreach (var placed in cell.Versions[i].Record.Persistent.Concat(cell.Versions[i].Record.Temporary))
            {
                last[placed.FormKey] = (i, placed);
            }
        }
        return last;
    }

    private Fault? Late(CellVersions cell, ModKey plugin, IEnumerable<IPlacedGetter> read, HashSet<FormKey> combined, ushort date)
    {
        // the game compares the top byte of the form ids, which light plugins share
        bool SameSlot(ModKey a) => a == cell.Key.ModKey || (world.Light.Contains(a) && world.Light.Contains(cell.Key.ModKey));
        var late = read.Where(r => combined.Contains(r.FormKey) && SameSlot(r.FormKey.ModKey) && Dates.IsLate(r, date)).Select(r => r.FormKey).ToList();
        return late.Count == 0 ? null : new Fault(plugin, $"has {late.Count} combined references without a date or dated after the combined meshes, such as {late[0]}");
    }

    private static Fault? LateLand(ICellGetter record, ModKey plugin, ushort date) =>
        record.Landscape is { } land && Dates.IsLate(land, date) ? new Fault(plugin, "has terrain without a date or dated after the combined meshes") : null;

    /// <summary>Combined references that plugins after the one with the meshes changed: the meshes still show them as they were.</summary>
    private static IEnumerable<Fault> Changed(CellVersions cell, Dictionary<FormKey, (int At, IPlacedGetter Record)> last, int owner, HashSet<FormKey> combined)
    {
        var before = new Dictionary<FormKey, IPlacedGetter>();
        foreach (var placed in cell.Versions.Take(owner + 1).SelectMany(v => v.Record.Persistent.Concat(v.Record.Temporary)).Where(p => combined.Contains(p.FormKey)))
        {
            before[placed.FormKey] = placed;
        }
        return before.Select(b => (Key: b.Key, last[b.Key].At, How: Difference(b.Value, last[b.Key].Record))).Where(c => c.At > owner && c.How is not null)
            .GroupBy(c => c.At).OrderBy(g => g.Key)
            .Select(g => new Fault(cell.Versions[g.Key].Plugin, $"changes {g.Count()} combined references, such as {g.First().Key}: {string.Join(", ", g.Select(c => c.How).Distinct())}"));
    }

    private static string? Difference(IPlacedGetter was, IPlacedGetter now)
    {
        if (now.IsDeleted != was.IsDeleted)
        {
            return "deleted";
        }
        if (((now.MajorRecordFlagsRaw ^ was.MajorRecordFlagsRaw) & InitiallyDisabled) != 0)
        {
            return "disabled or enabled";
        }
        if (was is not IPlacedObjectGetter a || now is not IPlacedObjectGetter b)
        {
            return null;
        }
        return a.Base.FormKey != b.Base.FormKey ? "another base"
            : a.Position != b.Position || a.Rotation != b.Rotation || (a.Scale ?? 1f) != (b.Scale ?? 1f) ? "moved"
            : a.MaterialSwap.FormKey != b.MaterialSwap.FormKey ? "another material"
            : null;
    }

    private IEnumerable<Fault> Missing(CellVersions cell, int owner, ICellGetter record)
    {
        var (plugin, meshes) = (cell.Versions[owner].Plugin, cell.Versions[owner].Record.CombinedMeshes!);
        if (!world.CanNameFiles(cell))
        {
            yield return new Fault(cell.Key.ModKey, "is a light plugin, for whose cells the game finds no files");
            yield break;
        }
        var folder = cell.Key.ModKey == world.Mods[0].ModKey ? "" : $"{cell.Key.ModKey.FileName}\\";
        var absent = meshes.Count(key => !files.Has($"meshes\\precombined\\{folder}{cell.Key.ID:x8}_{key:x8}_oc.nif"));
        if (absent > 0)
        {
            yield return new Fault(plugin, $"has {absent} of {meshes.Count} combined meshes without a file");
        }
        if (record.PreVisFilesTimestamp is > 0 && cell.MayHaveTome)
        {
            var named = cell.Whole.Where(v => !v.Record.InPreVisFileOf.IsNull).Select(v => v.Record.InPreVisFileOf.FormKey).LastOrDefault(cell.Key);
            // in the folder of the cell's own plugin, whichever the centre is of
            if (!files.Has($"vis\\{cell.Key.ModKey.FileName}\\{named.ID:x8}.uvd"))
            {
                yield return new Fault(cell.Whole.Last(v => v.Record.PreVisFilesTimestamp is > 0).Plugin, "has previs without a tome");
            }
        }
    }
}
