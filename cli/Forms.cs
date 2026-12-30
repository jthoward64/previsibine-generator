// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

using Mutagen.Bethesda.Plugins;
using Noggog;

namespace Pvb;

/// <summary>Form ids as the patch plugin's records have them: by its list of masters.</summary>
public sealed class Forms
{
    /// <summary>The top byte of ids of no master, which the library writes nowhere.</summary>
    private const uint Unnamed = 0xFF;

    /// <summary>Masters a patch can have: from here on a tome's top bytes are of ids of its own.</summary>
    public const int Most = 0xFD;

    /// <summary>By the masters that every patch has first.</summary>
    public static Forms OfGame { get; } = new([.. LoadOrder.Fixed]);

    private readonly Dictionary<ModKey, uint> _index;

    public Forms(IReadOnlyList<ModKey> masters)
    {
        ArgumentOutOfRangeException.ThrowIfGreaterThan(masters.Count, Most);
        Masters = masters;
        _index = masters.Select((m, i) => (m, i)).ToDictionary(m => m.m, m => (uint)m.i);
    }

    public IReadOnlyList<ModKey> Masters { get; }

    /// <summary>0 for a null key. One of no master is by its lower three bytes alone.</summary>
    public uint Id(FormKey key) => key.IsNull ? 0 : _index.GetValueOrDefault(key.ModKey, Unnamed) << 24 | key.ID;

    public FormKey Key(uint id) => (int)(id >> 24) < Masters.Count ? new(Masters[(int)(id >> 24)], id & 0xFF_FFFF) : throw new PvbException($"{id:X8} is of no master of the patch");
}

/// <summary>Lays cells out as the library takes them, in memory the arena owns.</summary>
public sealed unsafe class CellLayout(Arena arena, Forms forms, Regions regions)
{
    private readonly Dictionary<IReadOnlyList<PartData>, nint> _parts = new(ReferenceEqualityComparer.Instance);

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
            Threshold = regions.Of(data.Cell),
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
        var to = new PvbRef
        {
            FormId = forms.Id(r.Key),
            Kind = r.Base.Kind,
            Model = arena.Text(r.Base.Model),
            Swap = Swap(r.Swap),
            SwapCount = (nuint)r.Swap.Count,
            Remap = r.Base.Remap ?? float.NaN,
            AlphaCutoff = r.AlphaCutoff ?? -1,
            Scale = r.Scale,
            RefFlags = r.RefFlags,
            BaseFlags = r.Base.Flags,
            Facts = r.Facts,
            Linked = arena.Array<uint>(r.Linked.Select(forms.Id).ToArray()),
            LinkedCount = (nuint)r.Linked.Count,
            Room = forms.Id(r.Room),
            Parts = Parts(r.Base.Parts),
            PartCount = (nuint)r.Base.Parts.Count,
        };
        (to.Leaf[0], to.Leaf[1]) = r.Base.Leaf ?? (float.NaN, float.NaN);
        Put(to.Pos, r.Position);
        Put(to.Rot, r.Rotation);
        Put(to.Obnd, r.Base.Bounds is { } low ? new P3Float(low.First.X, low.First.Y, low.First.Z) : new P3Float(float.NaN, float.NaN, float.NaN));
        Put(to.Obnd + 3, r.Base.Bounds is { } high ? new P3Float(high.Second.X, high.Second.Y, high.Second.Z) : new P3Float(float.NaN, float.NaN, float.NaN));
        return to;
    }

    private PvbSubstitution* Swap(IReadOnlyList<(string From, string To, float? Remap)> swap) =>
        arena.Array<PvbSubstitution>(swap.Select(s => new PvbSubstitution { From = arena.Text(s.From), To = arena.Text(s.To), Remap = s.Remap ?? float.NaN }).ToArray());

    /// <summary>Once for all references of a collection, which share the list.</summary>
    private PvbPart* Parts(IReadOnlyList<PartData> parts)
    {
        if (!_parts.TryGetValue(parts, out var made))
        {
            _parts[parts] = made = (nint)arena.Array<PvbPart>(parts.Select(Part).ToArray());
        }
        return (PvbPart*)made;
    }

    private PvbPart Part(PartData p) => new()
    {
        Model = arena.Text(p.Model),
        Swap = Swap(p.Swap),
        SwapCount = (nuint)p.Swap.Count,
        Remap = p.Remap ?? float.NaN,
        Placements = arena.Array<PvbPlacement>(p.Placements.Select(Placement).ToArray()),
        PlacementCount = (nuint)p.Placements.Count,
    };

    private static PvbPlacement Placement((P3Float Position, P3Float Rotation, float Scale) p)
    {
        var to = new PvbPlacement { Scale = p.Scale };
        Put(to.Pos, p.Position);
        Put(to.Rot, p.Rotation);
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
