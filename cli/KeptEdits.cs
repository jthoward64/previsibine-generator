// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;

namespace Pvb;

/// <summary>A field of a cell that <paramref name="Of"/> changed and <paramref name="LostTo"/> has as before.</summary>
public sealed record KeptEdit(FormKey Cell, string Field, ModKey Of, ModKey LostTo);

/// <summary>Takes back edits of a cell that are lost only because a later plugin's copy of it was made without them: that
/// copy has the field as the plugin's own masters do, or not at all.</summary>
public sealed class KeptEdits
{
    private static readonly Field[] Fields =
    [
        new("editor id", c => c.EditorID is not null, new(false) { EditorID = true }),
        new("location", c => !c.Location.IsNull, new(false) { Location = true }),
        new("regions", c => c.Regions is not null, new(false) { Regions = true }),
        new("encounter zone", c => !c.EncounterZone.IsNull, new(false) { EncounterZone = true }),
        new("music", c => !c.Music.IsNull, new(false) { Music = true }),
        new("acoustic space", c => !c.AcousticSpace.IsNull, new(false) { AcousticSpace = true }),
        new("image space", c => !c.ImageSpace.IsNull, new(false) { ImageSpace = true }),
        new("water", c => !c.Water.IsNull, new(false) { Water = true }),
        new("water height", c => c.WaterHeight is not null, new(false) { WaterHeight = true }),
        new("water velocity", c => c.WaterVelocity is not null, new(false) { WaterVelocity = true }),
        new("lighting", c => c.Lighting is not null, new(false) { Lighting = true }),
        new("lighting template", c => !c.LightingTemplate.IsNull, new(false) { LightingTemplate = true }),
        new("god rays", c => !c.GodRays.IsNull, new(false) { GodRays = true }),
        new("sky region", c => !c.SkyAndWeatherFromRegion.IsNull, new(false) { SkyAndWeatherFromRegion = true }),
        new("water environment map", c => c.WaterEnvironmentMap is not null, new(false) { WaterEnvironmentMap = true }),
        new("height data", c => c.MaxHeightData is not null, new(false) { MaxHeightData = true }),
    ];

    /// <summary>Of each plugin, with those of its masters.</summary>
    private readonly Dictionary<ModKey, HashSet<ModKey>> _masters = [];

    public KeptEdits(World world)
    {
        // a plugin comes after its masters
        foreach (var mod in world.Mods)
        {
            var masters = mod.ModHeader.MasterReferences.Select(m => m.Master).ToList();
            _masters[mod.ModKey] = [.. masters, .. masters.SelectMany(m => _masters[m])];
        }
    }

    /// <summary>Puts the lost edits of a cell in <paramref name="copy"/>, a copy of its winner.</summary>
    public IEnumerable<KeptEdit> Restore(CellVersions cell, Cell copy)
    {
        var versions = cell.Whole.ToList();
        if (versions.Count < 3)
        {
            yield break;
        }
        // for each version, that of its masters
        var bases = versions.Select((v, i) => versions.Take(i).LastOrDefault(m => _masters[v.Plugin].Contains(m.Plugin)).Record).ToList();
        foreach (var field in Fields)
        {
            var last = versions.Count - 1;
            while (last >= 0 && !(field.Has(versions[last].Record) && !(bases[last] is { } was && field.Same(was, versions[last].Record))))
            {
                last--;
            }
            if (last >= 0 && last < versions.Count - 1 && !field.Same(versions[last].Record, versions[^1].Record))
            {
                copy.DeepCopyIn(versions[last].Record, out _, field.Mask);
                yield return new KeptEdit(cell.Key, field.Name, versions[last].Plugin, versions[^1].Plugin);
            }
        }
    }

    private sealed record Field(string Name, Func<ICellGetter, bool> Has, Cell.TranslationMask Mask)
    {
        public bool Same(ICellGetter a, ICellGetter b) => a.Equals(b, Mask);
    }
}
