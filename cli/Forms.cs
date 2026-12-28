// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using Mutagen.Bethesda.Plugins;
using Noggog;

namespace Pvb;

/// <summary>Form ids as the patch plugin's records have them: by its list of masters.</summary>
public sealed class Forms
{
    private readonly Dictionary<ModKey, uint> _index;

    public Forms(IReadOnlyList<ModKey> masters)
    {
        if (masters.Count > 0xFE)
        {
            throw new PvbException($"the patch would need {masters.Count} masters, and a plugin has at most 254: build fewer cells at once");
        }
        Masters = masters;
        _index = masters.Select((m, i) => (m, i)).ToDictionary(m => m.m, m => (uint)m.i);
    }

    public IReadOnlyList<ModKey> Masters { get; }

    /// <summary>0 for a null key.</summary>
    public uint Id(FormKey key) => key.IsNull ? 0 : _index[key.ModKey] << 24 | key.ID;

    public FormKey Key(uint id) => new(Masters[(int)(id >> 24)], id & 0xFF_FFFF);
}

/// <summary>Lays cells out as the library takes them, in memory the arena owns.</summary>
public sealed unsafe class CellLayout(Arena arena, Forms forms)
{
    public PvbCell Cell(CellData data, Choice choice)
    {
        var world = data.Cell.Worldspace;
        var (x, y) = world is null ? default : data.Cell.Grid;
        var physics = data.Physics.Select(forms.Id).ToArray();
        return new PvbCell
        {
            FormId = forms.Id(data.Cell.Key),
            Plugin = arena.Text(data.Cell.Key.ModKey.FileName),
            Exterior = Bool(world is not null),
            WorldspaceId = world is null ? 0 : forms.Id(world.Key),
            WorldspacePlugin = world is null ? default : arena.Text(world.Key.ModKey.FileName),
            GridX = x,
            GridY = y,
            LandDeltas = data.Land is { } land ? arena.Array<sbyte>(land.Deltas) : null,
            LandId = data.Land is { } l ? forms.Id(l.Key) : 0,
            LandOffset = data.Land?.Offset ?? 0f,
            DefaultLand = data.DefaultLand,
            Markers = arena.Array<PvbMarker>(data.Markers.Select(Marker).ToArray()),
            MarkerCount = (nuint)data.Markers.Count,
            Refs = arena.Array<PvbRef>(data.Refs.Select(Ref).ToArray()),
            RefCount = (nuint)data.Refs.Count,
            Physics = arena.Array<uint>(physics),
            PhysicsCount = (nuint)physics.Length,
            Combined = arena.Array<uint>(data.Combined.ToArray()),
            CombinedCount = (nuint)data.Combined.Count,
            Precombine = Bool(choice.Precombine),
            Previs = Bool(choice.Previs),
        };
    }

    private PvbRef Ref(RefData r)
    {
        var swap = r.Swap.Select(s => new PvbSubstitution { From = arena.Text(s.From), To = arena.Text(s.To), Remap = s.Remap ?? float.NaN }).ToArray();
        var to = new PvbRef
        {
            FormId = forms.Id(r.Key),
            Kind = r.Kind,
            Model = arena.Text(r.Model),
            Swap = arena.Array<PvbSubstitution>(swap),
            SwapCount = (nuint)swap.Length,
            Remap = r.Remap ?? float.NaN,
            Scale = r.Scale,
            RefFlags = r.RefFlags,
            BaseFlags = r.BaseFlags,
            Facts = r.Facts,
            Linked = arena.Array<uint>(r.Linked.Select(forms.Id).ToArray()),
            LinkedCount = (nuint)r.Linked.Count,
            Room = forms.Id(r.Room),
        };
        (to.Leaf[0], to.Leaf[1]) = r.Leaf ?? (float.NaN, float.NaN);
        Put(to.Pos, r.Position);
        Put(to.Rot, r.Rotation);
        Put(to.Obnd, r.Bounds is { } low ? new P3Float(low.First.X, low.First.Y, low.First.Z) : new P3Float(float.NaN, float.NaN, float.NaN));
        Put(to.Obnd + 3, r.Bounds is { } high ? new P3Float(high.Second.X, high.Second.Y, high.Second.Z) : new P3Float(float.NaN, float.NaN, float.NaN));
        return to;
    }

    private PvbMarker Marker(MarkerData m)
    {
        var to = new PvbMarker
        {
            FormId = forms.Id(m.Key),
            Portal = Bool(m.Portal),
            Master = Bool(m.Master),
            Scale = m.Scale,
            Linked = arena.Array<uint>(m.Linked.Select(forms.Id).ToArray()),
            LinkedCount = (nuint)m.Linked.Count,
        };
        Put(to.Pos, m.Position);
        Put(to.Rot, m.Rotation);
        Put(to.HalfExtents, m.HalfExtents);
        return to;
    }

    private static void Put(float* to, P3Float v) => (to[0], to[1], to[2]) = (v.X, v.Y, v.Z);

    private static byte Bool(bool v) => v ? (byte)1 : (byte)0;
}
